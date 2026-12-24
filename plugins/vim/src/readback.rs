//! Position readback after a history step or a canonical correction.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::Error;

use crate::{
    Edit, Effect, Mode, Pos, Undone, Vim, counted, edited, minimal_edit,
};

/// Where a Visual put began, kept to place the cursor on undo and redo.
#[derive(Clone, Copy, Debug)]
pub struct VisualPut {
    pub origin: Pos,
    /// The first and the last line put.
    pub lines: (usize, usize),
    /// The last line an undo of a put over a block gives back.
    pub back: Option<usize>,
    pub unchanged: bool,
    /// An undo of it goes on with the change before, both being of a
    /// block insert that was refused.
    pub goes_on: bool,
    /// What was put, for the next `gv`.
    pub ends: (Pos, Pos),
}

/// A change that found nothing to change. Neovim still undoes it, but
/// the Buffer has no revision of it and is not modified.
#[derive(Clone, Copy, Debug)]
pub struct Idle {
    /// Changes stood undone, which no redo reaches any more.
    cut: bool,
}

/// The cursor and named marks before one change.
#[derive(Debug)]
pub struct Change {
    pub cursor: (usize, usize),
    pub put: Option<VisualPut>,
    pub want: usize,
    pub marks: Vec<(char, Pos)>,
    /// Its lines changed where they stand, for a redo of it.
    pub in_place: bool,
    /// It is one change of its lines, as all but a put over a block and
    /// what a macro or a repeat makes are.
    pub whole: bool,
    /// Its cursor is where a selection was started.
    pub selected: bool,
    /// The first and the last line it left.
    pub lines: (usize, usize),
    pub idle: Option<Idle>,
}

impl Change {
    /// Whether a step from line `top` on is this change. The records
    /// do not count what another Client changed.
    const fn made(&self, top: usize) -> bool {
        self.lines.0 <= top + 1 && top <= self.lines.1 + 1
    }

    /// The lines an operator was on when a step from `top` to `bottom`
    /// is of it: those it had nothing to change in too.
    fn stands(&self, top: usize, bottom: usize) -> Option<(usize, usize)> {
        let (first, last) = self.lines;
        (self.in_place && first <= top && bottom <= last).then_some(self.lines)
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
    let at = cut.start;
    vim.buffer_state.text.replace_range(cut, &edit.text);
    vim.replacing.changed(at);
    vim.marked(core::slice::from_ref(&edit));
}

impl Vim {
    /// What a change that finds nothing to change answers: `.` repeats
    /// it, and it is a step for `u`.
    pub(crate) fn nothing_changed(&mut self) -> Effect {
        if !self.is_paged() {
            let here = self.position();
            let undone = &mut self.buffer_state.undone;
            undone.idle = Some(undone.saved.unwrap_or(here));
        }
        Effect::Edits(Vec::new())
    }

    /// Where a macro that makes its first change was typed: as in
    /// Neovim, an undo goes back there. The run is one step, so that of
    /// its changes that found nothing is this one now.
    pub(super) fn run_began(&mut self) -> Option<(usize, usize)> {
        if core::mem::take(&mut self.macros.idle) {
            self.buffer_state.undone.before.pop();
        }
        let (at, want) = self.macros.began?;
        self.buffer_state.undone.want = want;
        Some(at)
    }

    /// The step of `nothing_changed`, once no text can join it. A run
    /// of a macro or `:g` is one step whatever it holds.
    pub(super) fn idled(&mut self, changed: bool) {
        if !changed && matches!(self.mode, Mode::Insert | Mode::Replace) {
            return;
        }
        let undone = &mut self.buffer_state.undone;
        let cut = undone.count + undone.older > 0;
        let Some(cursor) = undone.idle.take() else { return };
        // The first change of a `.`, which is no part of a macro.
        let alone = self.repeat.first && !self.macros.joined;
        let run = self.macros.fed && !alone;
        let one = self.macros.joined || self.macros.idle;
        let began = self.macros.began;
        if changed || self.global.busy || run && (one || began.is_none()) {
            return;
        }
        self.macros.idle = run;
        let cursor = began.map_or(cursor, |(at, _)| at);
        self.repeat.first = false;
        self.snapshot(None, cursor, None);
        if let Some(change) = self.buffer_state.undone.before.last_mut() {
            change.idle = Some(Idle { cut });
        }
    }

    /// `u`, and Ctrl-r to `redo`: a revision of the Buffer, or a step
    /// that changed no text, which is over at once.
    pub(crate) fn history(&mut self, redo: bool) -> Effect {
        let undone = &mut self.buffer_state.undone;
        let idle = |change: &Change| change.idle;
        let next = undone.next_change(redo);
        if let Some(change) = next.filter(|change| change.idle.is_some()) {
            let cursor = change.cursor;
            undone.step(redo);
            self.window.cursor = self.at_position(cursor);
            self.clamp();
            return Effect::Moved;
        }
        let last = undone.before.last().and_then(idle);
        if redo && next.is_none() && last.is_some_and(|idle| idle.cut) {
            return self.error("Already at newest change");
        }
        if redo { Effect::Redo } else { Effect::Undo }
    }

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

    /// Whether the undo just made is only a part of one, and another is to
    /// follow it: an arrow key ends a step inside a block insert, which
    /// is taken back whole when it is refused.
    ///
    /// ```
    /// use reovim_plugin_vim::{Effect, Vim};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\n");
    /// vim.ran(|vim| vim.replace(0, 1, "x".into()));
    /// vim.ran(|_| Effect::Undo);
    /// vim.loaded(b"ab\n");
    /// assert!(!vim.undoes_on(), "one step, and it is over");
    /// ```
    pub fn undoes_on(&mut self) -> bool {
        let undone = self.buffer_state.undone.next_change(true);
        let on =
            undone.and_then(|change| change.put).is_some_and(|put| put.goes_on);
        if on {
            self.buffer_state.undone.walking = Some(false);
        }
        on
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
    /// A redo of lines put far from the origin goes to the first of
    /// them, in the column the cursor wants now, as Neovim does.
    pub(super) fn restore_put(&mut self, put: VisualPut, redo: bool) {
        let (first, last) = put.lines;
        let near = (first..=last + 2).contains(&(put.origin.line + 1));
        self.window.cursor = if redo && !near {
            let start = self.line_at(first).unwrap_or(0);
            self.at_screen_column(start, self.window.want)
        } else {
            self.byte_at(put.origin)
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
    /// and at the bottom on redo of other than lines changed in place.
    pub(super) fn undone_cursor(
        &mut self,
        (top, bottom, end): (usize, usize, usize),
        redo: bool,
        lines: usize,
    ) {
        let index = self.buffer_state.undone.step(redo);
        let before = index.map(|i| &self.buffer_state.undone.before[i]);
        let stands = before.and_then(|change| change.stands(top, bottom));
        let whole =
            stands.is_some() && before.is_some_and(|change| change.whole);
        let below = end - bottom;
        let (top, bottom) = stands.unwrap_or((top, bottom));
        let end = bottom + below;
        // The lines of a put may begin above where the text differs, being
        // like those around them.
        let put = before.and_then(|change| change.put);
        let first = put.map_or(top, |put| top.min(put.lines.0));
        let bottom = put
            .filter(|_| !redo)
            .and_then(|put| put.back)
            .map_or(bottom, |back| back.min(self.line_count() - 1));
        if !redo && let Some(change) = before {
            self.buffer_state.marks.local.extend(change.marks.iter().copied());
        }
        if let Some(put) = before.and_then(|change| change.put) {
            self.restore_put(put, redo);
        } else {
            self.window.cursor =
                self.undo_position(before, (top, end), redo, lines);
            self.clamp();
        }
        self.reached("undo");
        self.window.want = self.wanted();
        self.buffer_state
            .marks
            .local
            .insert('[', Pos { line: first, column: 0 });
        self.buffer_state
            .marks
            .local
            .insert(']', Pos { line: bottom, column: 0 });
        let dot = if redo && !whole { bottom } else { first };
        self.buffer_state.marks.local.insert('.', Pos { line: dot, column: 0 });
    }

    /// An undo goes back to where the cursor is now, though the insert
    /// begins elsewhere. Not in a macro that has undone something: as in
    /// Neovim, what it changes then is undone to where the change is.
    pub(crate) fn undo_to_here(&mut self) {
        let run = self.macros.fed && !self.repeat.replaying;
        if run && self.macros.began.is_none() {
            return;
        }
        self.buffer_state.undone.saved = Some(self.position());
    }

    /// `edit`, a step's from the text held to `text`, on the lines the
    /// step's change was made on: a put of lines before their like
    /// looks the same as one after them.
    pub(super) fn where_made(
        &self,
        edit: Edit,
        text: &str,
        redo: Option<bool>,
    ) -> Edit {
        let undone = &self.buffer_state.undone;
        let Some(change) = redo.and_then(|redo| undone.next_change(redo))
        else {
            return edit;
        };
        let (at, len) = (counted(edit.at), counted(edit.len));
        let (long, size) = if len == 0 {
            (text, edit.text.len())
        } else {
            (&*self.buffer_state.text, len)
        };
        if len != 0 && !edit.text.is_empty() {
            return edit;
        }
        let bytes = long.as_bytes();
        let put = size - len;
        let made = |line: usize| {
            let starts = long.match_indices('\n').map(|(at, _)| at + 1);
            let from = core::iter::once(0).chain(starts).nth(line)?;
            let same =
                from < at && bytes[from..at] == bytes[from + size..at + size];
            let put = String::from(long.get(from..from + put)?);
            same.then(|| edited(from, len, put, edit.join))
        };
        // `o` changes its line's end, and the line it adds is the next.
        let first = change.lines.0;
        let next = change.put.is_none().then(|| first.saturating_add(1));
        made(first).or_else(|| next.and_then(made)).unwrap_or(edit)
    }

    /// Whether `edit` only takes whole lines away.
    pub(super) fn takes_lines(&self, edit: &Edit) -> bool {
        let text = &self.buffer_state.text;
        let (from, to) = (counted(edit.at), counted(edit.at + edit.len));
        let gone = &text[from..to];
        let starts = self.line_start(from) == from;
        edit.text.is_empty()
            && !gone.is_empty()
            && (starts && (gone.ends_with('\n') || to == text.len())
                || gone.starts_with('\n') && self.line_end(to) == to)
    }

    /// Where an undo, or a `redo`, of the lines from `top` up to `end`
    /// leaves the cursor. As nvim, it goes back to where it was when it
    /// was in these lines or beside them, a closed fold being one line,
    /// and an undo also to where a selection was started or a `:` line
    /// typed. `lines` is the count before the step.
    pub(super) fn undo_position(
        &self,
        before: Option<&Change>,
        (top, end): (usize, usize),
        redo: bool,
        lines: usize,
    ) -> usize {
        let now = self.line_count();
        let back = |change: &&Change| {
            (top..=end + 1).contains(&(change.cursor.0 + 1))
                || self.ends_above(change.cursor.0, top)
                || !redo && change.selected && change.made(top)
        };
        let line = before.filter(back).map_or(top, |change| change.cursor.0);
        let line = line.min(now - 1);
        let start = self.line_at(line).unwrap_or(0);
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
            (None, Some(cursor)) => {
                self.window.cursor = self.at_position(cursor);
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
