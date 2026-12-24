//! Position readback after a history step or a canonical correction.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::Error;

use crate::{Edit, Effect, Mode, Pos, Vim, counted, edited, minimal_edit};

/// As many records as a Buffer keeps states.
const RECORDS: usize = 4096;

const KEPT: Made = Made::Kept { undone: false };

/// Where a Visual put began, kept to place the cursor on undo and redo.
#[derive(Clone, Copy, Debug)]
pub struct VisualPut {
    pub origin: Pos,
    /// The first and the last line put.
    pub lines: (usize, usize),
    /// The last line an undo of a put over a block gives back.
    pub back: Option<usize>,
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
    /// It stands undone itself.
    undone: bool,
}

/// What became of a change on its way to the Buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Made {
    /// Shown here, and not yet taken by the draft.
    Here,
    /// In the draft, which has not heard the number of its state.
    Sent,
    /// The state of this number, or for an idle one the state it is on.
    State(u64),
    /// In the draft only, as the Buffer had no room for it. The draft
    /// steps over these itself, in their order.
    Kept { undone: bool },
    /// No state of its own: it was refused.
    Nothing,
}

/// The cursor and named marks before one change.
#[derive(Debug)]
pub struct Change {
    pub made: Made,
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
    /// Whether it asks for the number of its state.
    fn waits(&self) -> bool {
        self.made == Made::Sent
            || self.made == Made::Here && self.idle.is_some()
    }

    /// The lines an operator was on when a step from `top` to `bottom`
    /// is of it: those it had nothing to change in too.
    fn stands(&self, top: usize, bottom: usize) -> Option<(usize, usize)> {
        let (first, last) = self.lines;
        (self.in_place && first <= top && bottom <= last).then_some(self.lines)
    }
}

/// Where the cursor and the marks were before each change, for undo
/// to put them back as nvim does. A step finds its record by the number
/// of the state it crosses, as the history is shared: the steps of
/// other Clients, and those from before the file was opened here, are
/// in it too and have none.
#[derive(Debug, Default)]
pub struct Undone {
    pub before: Vec<Change>,
    /// An undo (`false`) or redo (`true`) is waiting for its reload.
    /// Never outlives one key, so the Buffer state carries it.
    pub walking: Option<bool>,
    /// The state that undo takes back, or that redo makes again.
    crossing: u64,
    /// The record of a step the draft made itself, instead of `crossing`.
    stepped: Option<usize>,
    /// The state shown, once the host has told it.
    pub at: Option<u64>,
    /// How many states a redo can make again.
    ahead: usize,
    /// A command such as `:d` or `:g` may move before the snapshot.
    /// Keep the original wanted column until then.
    pub want: usize,
    /// A `:` line records where it was typed, and an operator on a
    /// selection where that began.
    pub saved: Option<(usize, usize)>,
    /// A Visual put can start far from the cursor at the last key.
    pub put: Option<VisualPut>,
    /// Where a change that found nothing to change was made.
    pub idle: Option<(usize, usize)>,
}

impl Undone {
    /// A new change: no redo reaches what stood undone any more.
    pub(super) fn keep(&mut self, change: Change) {
        self.ahead = 0;
        self.before.retain(|c| {
            !c.idle.is_some_and(|idle| idle.undone)
                && c.made != (Made::Kept { undone: true })
        });
        if self.before.len() == RECORDS {
            self.before.remove(0);
        }
        self.before.push(change);
    }

    /// Everything the draft kept is in the state `head` now, whose place
    /// is that of the first change.
    fn stored(&mut self, head: u64) {
        let Some(first) = self.before.iter().position(|c| c.made == KEPT)
        else {
            return;
        };
        self.before[first].made = Made::State(head);
        for change in self.with(KEPT) {
            change.made = Made::Nothing;
        }
        for change in self.with(Made::Sent) {
            change.made = Made::Nothing;
        }
    }

    fn with(&mut self, made: Made) -> impl Iterator<Item = &mut Change> {
        self.before.iter_mut().filter(move |change| change.made == made)
    }

    const fn gone_over(&mut self) {
        self.ahead = match self.walking {
            Some(false) => self.ahead + 1,
            _ => self.ahead.saturating_sub(1),
        };
    }

    /// The newest records, as far as the last one with a number.
    fn unnumbered(&mut self) -> impl Iterator<Item = &mut Change> {
        let newest = self.before.iter_mut().rev();
        newest.take_while(|change| !matches!(change.made, Made::State(_)))
    }

    /// The record of the step under way, if the change was made here.
    pub(super) fn crossed(&self) -> Option<&Change> {
        if let Some(index) = self.stepped {
            return self.before.get(index);
        }
        let state = Made::State(self.crossing);
        let mut own = self.before.iter().rev().filter(|c| c.idle.is_none());
        own.find(|change| change.made == state)
    }

    /// The idle step that an undo or a redo takes before any state, and
    /// where its cursor was.
    fn next_idle(
        &mut self,
        redo: bool,
    ) -> Option<(&(usize, usize), &mut Idle)> {
        // Among the changes the draft keeps the order tells where a step
        // is, as they have no numbers.
        let kept = |undone| move |c: &Change| c.made == Made::Kept { undone };
        let last = self.before.iter().rposition(kept(false));
        let next = self.before.iter().position(kept(true));
        let on = last.map_or(0, |at| at + 1)..next.unwrap_or(self.before.len());
        let at = self.at.map(Made::State);
        let here = |c: &&mut Change| {
            matches!(c.made, Made::Here | Made::Sent)
                || Some(c.made) == at
                || last.is_some() && c.idle.is_some()
        };
        // A redo passes over what is not undone, but an undo stops there.
        let step =
            |c: &&mut Change| c.idle.map_or(!redo, |idle| idle.undone == redo);
        let mut changes = self.before[on].iter_mut().filter(here);
        let next = if redo { changes.find(step) } else { changes.rfind(step) }?;
        next.idle.as_mut().map(|idle| (&next.cursor, idle))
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
        let ahead = undone.ahead;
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
            change.idle = Some(Idle { cut: ahead > 0, undone: false });
        }
        self.buffer_state.undone.ahead = ahead;
    }

    /// `u`, and Ctrl-r to `redo`: a revision of the Buffer, or a step
    /// that changed no text, which is over at once.
    pub(crate) fn history(&mut self, redo: bool) -> Effect {
        let undone = &mut self.buffer_state.undone;
        if let Some((&cursor, idle)) = undone.next_idle(redo) {
            idle.undone = !redo;
            self.window.cursor = self.at_position(cursor);
            self.clamp();
            return Effect::Moved;
        }
        let top = undone.next_idle(false);
        if redo && top.is_some_and(|(_, idle)| idle.cut) {
            return self.error("Already at newest change");
        }
        if redo { Effect::Redo } else { Effect::Undo }
    }

    /// The draft took the edits of the last change, which makes a state
    /// that has no number yet.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let typed = |c| keyed(Key::Char(c), origin::TYPED, &press);
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// vim.numbered(1);
    /// vim.key(typed('x'));
    /// assert!(!vim.waits_number());
    /// vim.sent();
    /// assert!(vim.waits_number());
    /// ```
    pub fn sent(&mut self) {
        let changes = self.buffer_state.undone.before.iter_mut().rev();
        let changes = changes.filter(|change| change.idle.is_none());
        let mut made = Made::Sent;
        for change in changes.take_while(|change| change.made == Made::Here) {
            change.made = core::mem::replace(&mut made, Made::Nothing);
        }
    }

    /// Whether the engine asks for the number of the state shown: a
    /// change or a reload has made it another.
    ///
    /// ```
    /// assert!(!reovim_plugin_vim::Vim::default().waits_number());
    /// ```
    #[must_use]
    pub fn waits_number(&self) -> bool {
        let undone = &self.buffer_state.undone;
        let newest = undone.before.iter().rev();
        undone.at.is_none() && !undone.before.is_empty()
            || undone.before.iter().any(|change| change.made == KEPT)
            || newest
                .take_while(|change| !matches!(change.made, Made::State(_)))
                .any(Change::waits)
    }

    /// The Buffer is at state `head`, which the last change the draft
    /// took made. Each one before it that waits made the state before.
    /// An undo of that state finds the place of its change by it.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let typed = |c| keyed(Key::Char(c), origin::TYPED, &press);
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abcd\n");
    /// vim.key(typed('$'));
    /// vim.key(typed('x'));
    /// vim.sent();
    /// vim.numbered(7);
    /// vim.key(typed('0'));
    /// vim.key(typed('u'));
    /// vim.crossed(7, 6);
    /// vim.loaded(b"abcd\n");
    /// assert_eq!(vim.position(), (0, 3));
    /// ```
    pub fn numbered(&mut self, head: u64) {
        let undone = &mut self.buffer_state.undone;
        undone.at = Some(head);
        undone.stored(head);
        let mut state = head;
        for change in undone.unnumbered().filter(|change| change.waits()) {
            let own = change.made == Made::Sent;
            change.made = Made::State(state);
            state = state.saturating_sub(u64::from(own));
        }
    }

    /// The draft gave up every edit whose state has no number yet.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let typed = |c| keyed(Key::Char(c), origin::TYPED, &press);
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// vim.key(typed('$'));
    /// vim.key(typed('x'));
    /// vim.sent();
    /// vim.dropped();
    /// vim.loaded(b"abc\n");
    /// // State 7 is of another Client, and so is its undo.
    /// vim.numbered(7);
    /// vim.key(typed('0'));
    /// vim.key(typed('u'));
    /// vim.crossed(7, 6);
    /// vim.loaded(b"abd\n");
    /// assert_eq!(vim.position(), (0, 0));
    /// ```
    pub fn dropped(&mut self) {
        self.buffer_state.undone.at = None;
        for change in self.buffer_state.undone.unnumbered() {
            change.made = Made::Nothing;
        }
    }

    /// Load `bytes` that another Client wrote: the cursor and the first
    /// line shown stay on their text. A window at the text's start stays
    /// there, so that a line put above the first is seen.
    ///
    /// ```
    /// use reovim_plugin_vim::Vim;
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\ndef\n");
    /// vim.goto("2");
    /// vim.followed(b"new\nabc\ndef\n");
    /// assert_eq!(vim.position(), (2, 0));
    /// ```
    pub fn followed(&mut self, bytes: &[u8]) -> Option<Edit> {
        let (text, _) = crate::raw::shown(bytes);
        let edit = minimal_edit(0, &self.buffer_state.text, &text, false);
        let moved = crate::edits::Moves::One(&edit);
        let marks = &self.buffer_state.marks;
        let top = match self.window.top {
            0 => 0,
            line => marks.window_position(Pos { line, column: 0 }, &moved).line,
        };
        let cursor = self.pos_at(self.window.cursor);
        let cursor = marks.window_position(cursor, &moved);
        let edit = self.loaded_edit(bytes)?;
        self.window.top = top;
        self.window.cursor = self.byte_at(cursor);
        self.resettled();
        Some(edit)
    }

    /// The undo or redo under way crossed the state numbered `state`
    /// and the Buffer is at `head` now, for the reload after it to place
    /// the cursor. A change that was not made here has no place kept:
    /// its first line is shown.
    ///
    /// ```
    /// use reovim_plugin_vim::{Effect, Vim};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\nXef\n");
    /// vim.ran(|_| Effect::Undo);
    /// vim.crossed(3, 2);
    /// vim.loaded(b"abc\ndef\n");
    /// assert_eq!(vim.position(), (1, 0));
    /// ```
    pub const fn crossed(&mut self, state: u64, head: u64) {
        let undone = &mut self.buffer_state.undone;
        undone.crossing = state;
        undone.stepped = None;
        undone.at = Some(head);
        undone.gone_over();
    }

    /// The Buffer had no room for what waits for a number: the draft
    /// keeps it, as one change.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let typed = |c| keyed(Key::Char(c), origin::TYPED, &press);
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abcd\n");
    /// vim.key(typed('$'));
    /// vim.key(typed('x'));
    /// vim.sent();
    /// vim.unstored();
    /// vim.key(typed('0'));
    /// vim.key(typed('u'));
    /// vim.stepped_over(true);
    /// vim.loaded(b"abcd\n");
    /// assert_eq!(vim.position(), (0, 3));
    /// ```
    pub fn unstored(&mut self) {
        let mut made = KEPT;
        for change in self.buffer_state.undone.with(Made::Sent) {
            change.made = core::mem::replace(&mut made, Made::Nothing);
        }
    }

    /// The undo (`back`) or redo under way went over a change the draft
    /// keeps, for the reload after it to place the cursor.
    /// See [`Self::unstored`] for an example.
    pub fn stepped_over(&mut self, back: bool) {
        let undone = &mut self.buffer_state.undone;
        let from = Made::Kept { undone: !back };
        let mut records = undone.before.iter();
        let index = if back {
            records.rposition(|change| change.made == from)
        } else {
            records.position(|change| change.made == from)
        };
        // With no record there is no place, as for another Client's.
        undone.stepped = Some(index.unwrap_or(usize::MAX));
        if let Some(change) = index.map(|index| &mut undone.before[index]) {
            change.made = Made::Kept { undone: back };
        }
        undone.at = None;
        undone.gone_over();
    }

    /// An edit that can never be is taken back alone. What the draft
    /// keeps from before it stays.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let mut vim = Vim::default();
    /// vim.loaded(b"abc\n");
    /// vim.numbered(1);
    /// vim.key(keyed(Key::Char('x'), origin::TYPED, &press));
    /// vim.sent();
    /// vim.taken_back();
    /// assert!(!vim.waits_number());
    /// ```
    pub fn taken_back(&mut self) {
        for change in self.buffer_state.undone.with(Made::Sent) {
            change.made = Made::Nothing;
        }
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
        let undone = self.buffer_state.undone.crossed();
        let on =
            undone.and_then(|change| change.put).is_some_and(|put| put.goes_on);
        if on {
            self.buffer_state.undone.walking = Some(false);
        }
        on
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
        let before = self.buffer_state.undone.crossed();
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
        let Some(change) = redo.and_then(|_| undone.crossed()) else {
            return edit;
        };
        let (at, len) = (counted(edit.at), counted(edit.len));
        let (long, size) = if len == 0 {
            (text, edit.text.len())
        } else {
            (&**self.buffer_state.text, len)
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
                || !redo && change.selected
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
        let Some(change) = self.buffer_state.undone.crossed() else {
            return;
        };
        match (change.put, change.cursor) {
            (Some(put), _) => self.restore_put(put, redo),
            (None, cursor) => {
                self.window.cursor = self.at_position(cursor);
                self.clamp();
            }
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
