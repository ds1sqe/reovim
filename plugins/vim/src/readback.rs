//! Position readback after a history step or a canonical correction.

use alloc::vec::Vec;
use reovim_kernel_interface::Error;

use crate::{Change, Edit, Pos, Undone, Vim, minimal_edit};

/// Where a Visual put began, kept to place the cursor on undo and redo.
#[derive(Clone, Copy, Debug)]
pub struct VisualPut {
    pub origin: Pos,
    /// Screen cell of `origin`, for a redo on a row far from it.
    pub cell: usize,
    pub redo_line: usize,
    pub unchanged: bool,
}

impl Undone {
    fn index(&self, redo: bool) -> Option<usize> {
        if self.older != 0 || self.newer != 0 {
            return None;
        }
        let made = self.before.len() - self.count;
        if redo {
            (self.count != 0).then_some(made)
        } else {
            made.checked_sub(1)
        }
    }

    /// A page may need its target window before the step completes.
    pub(super) fn next_change(&self, redo: bool) -> Option<&Change> {
        self.before.get(self.index(redo)?)
    }

    /// A step beyond the local records has no saved cursor. Cross
    /// those revisions again before using a local snapshot.
    pub(super) fn step(&mut self, redo: bool) -> Option<usize> {
        let index = self.index(redo);
        match (redo, index) {
            (true, Some(_)) => self.count -= 1,
            (false, Some(_)) => self.count += 1,
            (true, None) if self.older > 0 => self.older -= 1,
            (false, None) if self.newer > 0 => self.newer -= 1,
            (true, None) => self.newer += 1,
            (false, None) => self.older += 1,
        }
        index
    }
}

fn range(text: &str, edit: &Edit) -> Result<core::ops::Range<usize>, Error> {
    let from = usize::try_from(edit.at).map_err(|_| Error::Invalid)?;
    let to = from.checked_add(edit.text.len()).ok_or(Error::Invalid)?;
    if edit.len != edit.text.len() as u64
        || !text.is_char_boundary(from)
        || !text.is_char_boundary(to)
    {
        return Err(Error::Invalid);
    }
    Ok(from..to)
}

fn changes(
    text: &str,
    edits: &[Edit],
) -> Result<Vec<(core::ops::Range<usize>, Edit)>, Error> {
    if edits.len() > 256 {
        return Err(Error::NoSpace);
    }
    let (mut previous, mut total) = (0, 0_usize);
    let mut changes = Vec::new();
    for edit in edits {
        let cut = range(text, edit)?;
        if cut.start < previous {
            return Err(Error::Invalid);
        }
        total = total.checked_add(edit.text.len()).ok_or(Error::NoSpace)?;
        if total > 65_536 {
            return Err(Error::NoSpace);
        }
        previous = cut.end;
        let edit = minimal_edit(cut.start, &text[cut], &edit.text, false);
        changes.push((range(text, &edit)?, edit));
    }
    Ok(changes)
}

fn applied(vim: &mut Vim, (cut, edit): (core::ops::Range<usize>, Edit)) {
    if edit.len == 0 && edit.text.is_empty() {
        return;
    }
    vim.buffer_state.text.replace_range(cut, &edit.text);
    vim.marked(core::slice::from_ref(&edit));
}

impl Vim {
    /// Cancel the pending undo or redo cursor before reloading after
    /// a refusal. The reload still follows any change to the text.
    ///
    /// ```
    /// use reovim_plugin_vim::{Effect, Vim};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\ndef");
    /// vim.begin(4);
    /// vim.ran(|_| Effect::Undo);
    /// vim.history_refused();
    /// vim.loaded(b"xbc\ndef");
    /// assert_eq!(vim.position(), (1, 0));
    /// ```
    pub const fn history_refused(&mut self) {
        self.buffer_state.undone.walking = None;
    }

    /// A changed reload outside a history step can bring in another
    /// Client's edits. A saved Visual anchor might now name a different
    /// revision, so leave subsequent steps to the ordinary cursor rules.
    pub(super) fn reloaded_cursor(&mut self) {
        for change in &mut self.buffer_state.undone.before {
            change.put = None;
        }
        self.window.cursor = self.window.cursor.min(self.bound());
    }

    /// Undo and redo keep the original byte column. A different
    /// line may end sooner or have a character spanning that byte.
    /// A redo on the first replacement row, far from the origin, keeps
    /// the origin's screen column instead, as Neovim does.
    pub(super) fn restore_put(&mut self, put: VisualPut, redo: bool) {
        let mut pos = put.origin;
        if redo {
            pos.line = put.redo_line;
        }
        self.window.cursor = if redo && pos.line != put.origin.line {
            let line = pos.line.min(self.line_count() - 1);
            let start = self.line_at(line).unwrap_or(0);
            self.at_screen_column(start, put.cell)
        } else {
            self.byte_at(pos)
        };
        self.clamp();
    }

    /// Where an undo, or a `redo`, of lines `top` to `bottom` leaves the
    /// cursor. As nvim, an undo goes back to where it was when it was in
    /// these lines or beside them, but a `:` line starts at its range.
    /// `lines` is the count before the step.
    pub(super) fn undo_position(
        &self,
        before: Option<&Change>,
        (top, bottom): (usize, usize),
        redo: bool,
        lines: usize,
    ) -> usize {
        let now = self.line_count();
        let back = |change: &&Change| {
            let (line, _) = change.cursor;
            let keys = !redo && !change.colon;
            line + 1 == top && (now < lines || keys)
                || keys && (top..=bottom + 1).contains(&line)
        };
        let line = before.filter(back).map_or(top, |change| change.cursor.0);
        let start = self
            .line_at(line)
            .unwrap_or_else(|| self.line_at(now - 1).unwrap_or(0));
        let want = match before {
            Some(change) if !redo => change.want,
            _ => self.window.want,
        };
        match before {
            Some(_) if now != lines => self.at_screen_column(start, want),
            Some(change) if change.cursor.0 == line => {
                self.at_column(start, change.cursor.1)
            }
            _ => self.at_screen_column(start, self.window.want),
        }
    }

    /// A successful history step can replace a selection by identical
    /// bytes. It still crosses one snapshot, without moving any marks.
    pub(super) fn unchanged_history(&mut self, walking: Option<bool>) {
        let Some(redo) = walking else { return };
        let undone = &mut self.buffer_state.undone;
        let put = undone.next_change(redo).and_then(|change| change.put);
        // Undoing a later Client's edit can return the bytes this
        // window already shows. A put that changed them still waits.
        if put.is_some_and(|put| !put.unchanged) {
            return;
        }
        undone.step(redo);
        let Some(put) = put else { return };
        self.restore_put(put, redo);
        self.window.want = self.wanted();
    }

    /// Apply bounded canonical overwrite spans without a new edit or undo step.
    /// Validate all UTF-8 boundaries and ranges before changing retained text.
    ///
    /// ```
    /// use reovim_plugin_vim::{Vim, edited};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\n");
    /// vim.loaded_spans(&[edited(1, 1, "C".into(), false)]).unwrap();
    /// assert_eq!(vim.text(), "aC\n");
    /// ```
    ///
    /// # Errors
    /// `Invalid` for lossy text, overlapping or non-overwrite spans, bad
    /// ranges or scalar boundaries; `NoSpace` above 256 spans or 64 KiB.
    pub fn loaded_spans(&mut self, edits: &[Edit]) -> Result<(), Error> {
        if self.buffer_state.raw.is_some() {
            return Err(Error::Invalid);
        }
        let changes = changes(&self.buffer_state.text, edits)?;
        for edit in changes {
            applied(self, edit);
        }
        self.resettled();
        Ok(())
    }
}
