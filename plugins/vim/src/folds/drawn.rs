//! A closed fold is drawn as one line, and commands take it as one.

use crate::operator::{Extent, Motion, Span};
use crate::{Effect, Mode, Vim, counted};

impl Vim {
    /// The bytes of the drawn line `at` is on, its last newline not
    /// among them: a closed fold whole, or a line.
    pub(crate) fn drawn_line(&self, at: usize) -> (usize, usize) {
        let Some(fold) = self.window.folds.covering(self.fold_byte(at)) else {
            return (self.line_start(at), self.line_end(at));
        };
        // An operator asks after its edit too, before the folds move.
        let to = counted(fold.to).min(self.buffer_state.text.len());
        let ended = self.buffer_state.text.as_bytes()[..to].ends_with(b"\n");
        (counted(fold.from), to - usize::from(ended))
    }

    /// Whether the drawn line that `line` is of ends just above `below`.
    pub(crate) fn ends_above(&self, line: usize, below: usize) -> bool {
        self.line_at(line).is_some_and(|at| {
            self.pos_at(self.drawn_line(at).1).line + 1 == below
        })
    }

    pub(crate) fn in_fold(&self, at: usize) -> bool {
        self.window.folds.covering(self.fold_byte(at)).is_some()
    }

    /// The byte to look `at`'s fold up by. A fold ends before `range.to`,
    /// but the end of a last line with no newline is on that line.
    pub(crate) fn fold_byte(&self, at: usize) -> usize {
        let text = &self.buffer_state.text;
        let ended = text.is_empty() || text.ends_with('\n');
        if at == text.len() && !ended { at - 1 } else { at }
    }

    /// `w`, `e` and `b` step from the edge of the closed fold they are
    /// in, so none of its words count.
    pub(crate) fn leave_fold(&mut self, forward: bool) {
        if !self.in_fold(self.window.cursor) {
            return;
        }
        let (start, end) = self.drawn_line(self.window.cursor);
        self.window.cursor = if forward { self.last_char(end) } else { start };
    }

    /// What an operator takes from `start` when `motion` went to `end`:
    /// whole folds, as nvim's `do_pending_operator` has it. Lines take
    /// the folds at both ends. Characters do on the way down only, and
    /// not the fold in whose first column an exclusive motion stops.
    pub(crate) fn over_folds(
        &self,
        motion: Motion,
        (start, end, kind): Span,
    ) -> Span {
        let lines = kind == Extent::Linewise;
        // On a line's last character nvim's `l` and `$` go nowhere.
        let still = matches!(motion, Motion::Right | Motion::LineEnd)
            && end == self.line_end(start)
            && self.forward_char(start) == end;
        if !lines && (end <= start || still) {
            return (start, end, kind);
        }
        let (low, high) = (start.min(end), start.max(end));
        let from = self.fold_edge(low, false);
        let stops = kind == Extent::Exclusive && self.line_start(high) == high;
        let to = match self.fold_edge(high, true) {
            _ if stops || !self.in_fold(high) => high,
            // The caller adds an inclusive motion's last character.
            end if kind == Extent::Inclusive => self.prev_char(end),
            end => end,
        };
        if end < start { (to, from, kind) } else { (from, to, kind) }
    }

    /// `o`.
    pub(crate) fn open_below(&mut self) -> Effect {
        let (_, end) = self.drawn_line(self.window.cursor);
        let indent = self.indent_of(end);
        self.window.cursor = end;
        self.enter_insert();
        self.open_line(&indent)
    }

    /// `O`.
    pub(crate) fn open_above(&mut self) -> Effect {
        let (start, _) = self.drawn_line(self.window.cursor);
        let indent = self.indent_of(start);
        self.window.cursor = start;
        self.enter_insert();
        let effect = self.put_str(&alloc::format!("{indent}\n"));
        self.window.cursor -= 1;
        self.indent = Some(indent.len());
        effect
    }

    /// `p` and `P` of whole lines.
    pub(crate) fn paste_lines(
        &mut self,
        after: bool,
        n: usize,
        text: &str,
    ) -> Effect {
        let (start, end) = self.drawn_line(self.window.cursor);
        self.put_lines(if after { end } else { start }, after, n, text)
    }

    /// Whole lines `n` times before the line that starts at `edge` or,
    /// `after`, below the one that ends there.
    pub(crate) fn put_lines(
        &mut self,
        edge: usize,
        after: bool,
        n: usize,
        text: &str,
    ) -> Effect {
        let last = after && edge >= self.buffer_state.text.len();
        let at = edge + usize::from(after && !last);
        if !self.room((text.len() + 1).saturating_mul(n), n) {
            return Effect::Moved;
        }
        // Move only the separator. Any trailing blanks belong to the copy.
        let put = if last {
            alloc::format!("\n{text}").repeat(n)
        } else {
            alloc::format!("{text}\n").repeat(n)
        };
        let effect = self.replace(at, 0, put);
        self.window.cursor = self.first_non_blank(at + usize::from(last));
        self.clamp();
        effect
    }

    /// After a key: a selection covers the closed folds its ends are on,
    /// and Insert mode opens the one it starts, types or ends in; an
    /// arrow goes over it closed. `inserting` is whether the key was one
    /// of that mode's.
    pub(crate) fn fold_settled(&mut self, inserting: bool, effect: &Effect) {
        if self.selecting_again() {
            return;
        }
        let insert = matches!(self.mode, Mode::Insert | Mode::Replace);
        let typed = matches!(effect, Effect::Edits(_));
        if matches!(self.mode, Mode::Visual(_)) {
            self.select_folds();
        } else if (insert != inserting || insert && typed)
            && self.in_fold(self.window.cursor)
        {
            self.fold_reveal();
            // On the closed fold it was 0.
            self.window.want = self.wanted();
        }
    }

    /// Whether `.` is making its selection. As nvim, it looks at the closed
    /// folds only where that starts.
    pub(crate) const fn selecting_again(&self) -> bool {
        self.repeat.replaying && matches!(self.mode, Mode::Visual(_))
    }

    pub(crate) fn select_folds(&mut self) {
        let (anchor, cursor) = (self.window.anchor, self.window.cursor);
        self.window.anchor = self.fold_edge(anchor, cursor < anchor);
        self.window.cursor = self.fold_edge(cursor, cursor >= anchor);
    }

    /// The start or `end` of the closed fold `at` is in, or `at`.
    pub(crate) fn fold_edge(&self, at: usize, end: bool) -> usize {
        let (from, to) = self.drawn_line(at);
        match self.in_fold(at) {
            true if end => to,
            true => from,
            false => at,
        }
    }

    /// Opens every closed fold the cursor is in.
    pub(crate) fn open_fold(&mut self) {
        if self.in_fold(self.window.cursor) {
            self.fold_reveal();
        }
    }
}
