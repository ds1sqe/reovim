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
    /// What was put, for the next `gv`.
    pub ends: (Pos, Pos),
}

impl Change {
    /// Whether a step from line `top` on is this change. The records
    /// do not count what another Client changed.
    const fn made(&self, top: usize) -> bool {
        self.lines.0 <= top + 1 && top <= self.lines.1 + 1
    }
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

    /// Undo usually lands on the first changed line (`top`). Undoing
    /// an `o` instead lands one line above it, where the change began.
    /// That rule only applies when taking lines away, so undoing
    /// `jl:3,5d` still lands on line 3.
    ///
    /// A Visual put remembers where the selection began, even if
    /// its ends moved or its first line matched the replacement.
    ///
    /// `lines` counts lines before this undo or redo. A change of
    /// whole lines keeps the column the cursor wanted at the time of
    /// the change. A redo on the line it was made from has the column it
    /// was made at, and on another the column the cursor wants now.
    /// Neovim recomputes `curswant` lazily, so a change within its own
    /// lines such as `:s` can leave a new wanted column.
    ///
    /// Undo restores the saved named marks without wiping later marks.
    /// Redo has already shifted them through `marked`. Both keep `[`
    /// and `]` on the actual changed range, with `.` at the top on undo
    /// and at the bottom on redo.
    pub(super) fn undone_cursor(
        &mut self,
        top: usize,
        bottom: usize,
        redo: bool,
        lines: usize,
    ) {
        let index = self.buffer_state.undone.step(redo);
        let before = index.map(|i| &self.buffer_state.undone.before[i]);
        if !redo && let Some(change) = before {
            self.buffer_state.marks.local.extend(change.marks.iter().copied());
        }
        if let Some(put) = before.and_then(|change| change.put) {
            self.restore_put(put, redo);
        } else {
            self.window.cursor =
                self.undo_position(before, (top, bottom), redo, lines);
            self.clamp();
        }
        self.reached("undo");
        self.window.want = self.wanted();
        self.buffer_state.marks.local.insert('[', Pos { line: top, column: 0 });
        self.buffer_state
            .marks
            .local
            .insert(']', Pos { line: bottom, column: 0 });
        let dot = if redo { bottom } else { top };
        self.buffer_state.marks.local.insert('.', Pos { line: dot, column: 0 });
    }

    /// Where an undo, or a `redo`, of lines `top` to `bottom` leaves the
    /// cursor. As nvim, it goes back to where it was when it was in
    /// these lines or beside them, a closed fold being one line, and an
    /// undo also to where a selection was started or a `:` line typed.
    /// `lines` is the count before the step.
    pub(super) fn undo_position(
        &self,
        before: Option<&Change>,
        (top, bottom): (usize, usize),
        redo: bool,
        lines: usize,
    ) -> usize {
        let now = self.line_count();
        // A step that takes lines away leaves none below its first.
        let end = bottom + usize::from(now >= lines);
        let back = |change: &&Change| {
            (top..=end + 1).contains(&(change.cursor.0 + 1))
                || self.ends_above(change.cursor.0, top)
                || !redo && change.selected && change.made(top)
        };
        let line = before.filter(back).map_or(top, |change| change.cursor.0);
        let start = self
            .line_at(line)
            .unwrap_or_else(|| self.line_at(now - 1).unwrap_or(0));
        match before {
            Some(change) if !redo && now != lines => {
                self.at_screen_column(start, change.want)
            }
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
        let index = undone.step(redo);
        let cursor = index.map(|i| undone.before[i].cursor);
        match (put, cursor) {
            (Some(put), _) => self.restore_put(put, redo),
            (None, Some((line, column))) if !redo => {
                self.window.cursor = self.byte_at(crate::Pos { line, column });
                self.clamp();
            }
            _ => return,
        }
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
