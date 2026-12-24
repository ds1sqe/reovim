//! Where things are in the text: lines, columns, chars, and the
//! moves that keep the cursor where Vim keeps it.

use reovim_client_api::{combining, width};

use crate::operator::Motion;
use crate::{Effect, Mode, Vim, moved};

impl Vim {
    /// The line and column of `at`, in chars from 0.
    pub(crate) fn position_of(&self, at: usize) -> (usize, usize) {
        let (line, column) = self.buffer_state.text.place(at);
        let paging = self.buffer_state.paging;
        (paging.map_or(line, |page| page.first + at / page.stride), column)
    }

    /// Back from `position_of`, or as far as the text goes.
    pub(crate) fn at_position(&self, (line, column): (usize, usize)) -> usize {
        let line = line.min(self.line_count() - 1);
        self.at_column(self.line_at(line).unwrap_or(0), column)
    }

    /// The char at `at`, if the text reaches it.
    pub(crate) fn char_at(&self, at: usize) -> Option<char> {
        self.buffer_state.text[at.min(self.buffer_state.text.len())..]
            .chars()
            .next()
    }

    /// The last byte index the cursor may take: before a final `\n`,
    /// else the end of the text.
    pub(crate) fn bound(&self) -> usize {
        self.buffer_state.text.len()
            - usize::from(self.buffer_state.text.ends_with('\n'))
    }

    /// How many lines: one more than the `\n`s, except that a final
    /// `\n` ends a line instead of starting one; an empty text is one
    /// empty line.
    #[must_use]
    pub fn line_count(&self) -> usize {
        if let Some(page) = self.buffer_state.paging {
            return page.rows.max(1);
        }
        self.buffer_state.text.matches('\n').count() + 1
            - usize::from(self.buffer_state.text.ends_with('\n'))
    }

    /// Byte index where line `n` starts, if there is one.
    pub(crate) fn line_at(&self, n: usize) -> Option<usize> {
        if let Some(page) = self.buffer_state.paging {
            let at = n.checked_sub(page.first)?.checked_mul(page.stride)?;
            return (at <= self.bound()).then_some(at);
        }
        let at = self.buffer_state.text.line(n)?;
        (at <= self.bound()).then_some(at)
    }

    /// Byte index where the line `at` is on starts.
    pub(crate) fn line_start(&self, at: usize) -> usize {
        #[cfg(test)]
        self.buffer_state.text.walked();
        self.buffer_state.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Byte index of the newline ending the line `at` is on, or the
    /// end of the text.
    pub(crate) fn line_end(&self, at: usize) -> usize {
        #[cfg(test)]
        self.buffer_state.text.walked();
        self.buffer_state.text[at..]
            .find('\n')
            .map_or(self.buffer_state.text.len(), |i| at + i)
    }

    /// Whether a line starts at `at`. Unlike `line_start`, which walks back
    /// to it, this may be asked at every step of a count.
    pub(crate) fn starts_line(&self, at: usize) -> bool {
        self.buffer_state.text[..at]
            .bytes()
            .next_back()
            .is_none_or(|b| b == b'\n')
    }

    /// Whether a line ends at `at`, without the walk of `line_end`.
    fn ends_line(&self, at: usize) -> bool {
        matches!(self.char_at(at), None | Some('\n'))
    }

    /// The first char of the line `at` is on that is not a blank, or
    /// the line's end.
    pub(crate) fn first_non_blank(&self, at: usize) -> usize {
        let start = self.line_start(at);
        let end = self.line_end(at);
        let blanks = self.buffer_state.text[start..end]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(char::len_utf8)
            .sum::<usize>();
        start + blanks
    }

    /// The blanks a line starts with: what `autoindent` copies.
    pub(crate) fn indent_of(&self, at: usize) -> alloc::string::String {
        let start = self.line_start(at);
        self.buffer_state.text[start..self.first_non_blank(at)].into()
    }

    /// The last char of the line `at` is on, or its start when empty.
    pub(crate) fn last_char(&self, at: usize) -> usize {
        let end = self.line_end(at);
        if self.starts_line(end) { end } else { self.prev_char(end) }
    }

    /// The byte index of the char before `at`, its marks with it.
    pub(crate) fn prev_char(&self, at: usize) -> usize {
        let text = &self.buffer_state.text[..at];
        let base = text.trim_end_matches(combining);
        let mut chars = base.chars();
        match chars.next_back() {
            // Marks alone at a line's start.
            None | Some('\n') if base.len() < at => {
                text.char_indices().next_back().map_or(at, |(at, _)| at)
            }
            Some(_) => chars.as_str().len(),
            None => at,
        }
    }

    /// `column` chars into the line starting at `start`, or as far as
    /// the line goes.
    pub(crate) fn at_column(&self, start: usize, column: usize) -> usize {
        let end = self.line_end(start);
        let offset: usize = self.buffer_state.text[start..end]
            .chars()
            .take(column)
            .map(char::len_utf8)
            .sum();
        start + offset
    }

    /// The char whose screen cells reach `column` on the line
    /// starting at `start`, tabs at window stops, or as far as the line
    /// goes: where a wanted column lands.
    pub(crate) fn at_screen_column(
        &self,
        start: usize,
        column: usize,
    ) -> usize {
        let end = self.line_end(start);
        let mut cell = 0;
        let reached = |(at, c): (usize, char)| {
            cell = next_cell(cell, c, self.tabstop());
            (cell > column).then_some(start + at)
        };
        self.buffer_state.text[start..end]
            .char_indices()
            .find_map(reached)
            .unwrap_or(end)
    }

    /// Screen cells from `start` to `at` on one line.
    pub(crate) fn cells(&self, start: usize, at: usize) -> usize {
        self.buffer_state.text[start..at]
            .chars()
            .fold(0, |cell, c| next_cell(cell, c, self.tabstop()))
    }

    /// The screen cell the cursor wants and is shown at: its char's
    /// first cell, but a tab's last in normal mode, as nvim's
    /// `curswant` and cursor have it, and 0 on a closed fold.
    pub(crate) fn wanted(&self) -> usize {
        if !self.selecting_again() && self.in_fold(self.window.cursor) {
            return 0;
        }
        let start = self.line_start(self.window.cursor);
        let cells = self.cells(start, self.window.cursor);
        let here = self.buffer_state.text[self.window.cursor..].chars().next();
        match here {
            Some('\t') if !self.at_first_cell() => {
                next_cell(cells, '\t', self.tabstop()) - 1
            }
            _ => cells,
        }
    }

    /// Whether a tab shows the cursor on its first cell: in Insert, and
    /// at the low end of a selection.
    const fn at_first_cell(&self) -> bool {
        match self.mode {
            Mode::Insert | Mode::Replace => true,
            // A `.` takes as much again without a selection.
            Mode::Visual(_) => {
                !self.repeat.replaying
                    && self.window.cursor <= self.window.anchor
            }
            _ => false,
        }
    }

    /// Where `a` inserts: after the cursor's char, unless the line is
    /// empty.
    pub(crate) fn append_at(&self) -> usize {
        let at = self.window.cursor;
        self.forward_char(at).min(self.line_end(at))
    }

    /// Where Esc leaves the cursor: one char back unless at the
    /// line's start, as Vim does.
    pub(crate) fn stepped_back(&self) -> usize {
        if self.starts_line(self.window.cursor) {
            self.window.cursor
        } else {
            self.prev_char(self.window.cursor)
        }
    }

    /// Normal mode's cursor: on the last char, not past it.
    pub(crate) fn clamp(&mut self) {
        self.window.cursor = self.window.cursor.min(self.bound());
        if self.ends_line(self.window.cursor) {
            self.window.cursor = self.last_char(self.window.cursor);
        }
    }

    pub(crate) fn left(&mut self) -> Effect {
        if self.starts_line(self.window.cursor) {
            return Effect::Nothing;
        }
        self.go(self.prev_char(self.window.cursor))
    }

    /// One char back, and from a line's first column to the end of the
    /// line before: past its last char in a selection and where that
    /// line's break is taken, as nvim has it.
    pub(crate) fn back(&mut self, taking: bool) -> Effect {
        let at = self.window.cursor;
        if at == 0 || !self.starts_line(at) {
            return self.left();
        }
        let past = taking || matches!(self.mode, Mode::Visual(_));
        self.go(if past { at - 1 } else { self.last_char(at - 1) })
    }

    /// Whether an operator leaves none of `from` to `to` out, as nvim has
    /// it for `d<BS>` and `c<BS>`: not when it goes over empty lines only.
    pub(crate) fn takes_break(
        &self,
        motion: Motion,
        from: usize,
        to: usize,
    ) -> bool {
        let taken = &self.buffer_state.text[from..to];
        let empty =
            from == self.line_start(from) && taken.bytes().all(|b| b == b'\n');
        motion == (Motion::Back { taking: true }) && !empty
    }

    /// Past `n` chars from `at`, and how many its line had of them.
    pub(crate) fn past_chars(&self, mut at: usize, n: usize) -> (usize, usize) {
        let end = self.line_end(at);
        let mut left = n;
        while left > 0 && at < end {
            at = self.forward_char(at);
            left -= 1;
        }
        (at, n - left)
    }

    /// Past the char at `at` and its marks, or `at` at the text's end.
    pub(crate) fn forward_char(&self, at: usize) -> usize {
        let text = self.buffer_state.text.get(at..).unwrap_or_default();
        let mut chars = text.chars();
        let Some(c) = chars.next() else { return at };
        let rest = chars.as_str();
        let marks = if c == '\n' {
            0
        } else {
            rest.len() - rest.trim_start_matches(combining).len()
        };
        at + c.len_utf8() + marks
    }

    /// Charwise and block selections can include the line end, just
    /// as they can when moving down onto a short line.
    pub(crate) fn right(&mut self) -> Effect {
        let past =
            matches!(self.mode, Mode::Insert | Mode::Replace | Mode::Visual(_))
                || self.pending.running;
        let at = self.window.cursor;
        let next = self.forward_char(at);
        if self.ends_line(at) || !past && self.ends_line(next) {
            return Effect::Nothing;
        }
        self.go(next)
    }

    /// `$` with a count: `n - 1` lines down, then the last char, or
    /// the line's end for an operator and in a selection; a vertical
    /// motion after it wants the end of its line too. With no line
    /// below, a count fails, and its operator with it.
    pub(crate) fn line_end_motion(&mut self, n: usize) -> Effect {
        let down = self.repeat(n - 1, |v| v.vertical(true));
        self.keep_want = true;
        if n > 1 && down == Effect::Nothing {
            self.window.want = usize::MAX;
            return down;
        }
        let past = self.pending.running || matches!(self.mode, Mode::Visual(_));
        let to = if past {
            self.line_end(self.window.cursor)
        } else {
            self.last_char(self.window.cursor)
        };
        let end = self.go(to);
        self.window.want = usize::MAX;
        if down == Effect::Moved { down } else { end }
    }

    /// `%`: from the first bracket at or after the cursor on its line
    /// to the one it pairs with.
    pub(crate) fn percent(&mut self) -> Effect {
        let Some(to) = self.matching_bracket() else {
            return self.declined();
        };
        self.set_previous();
        self.go(to)
    }

    fn matching_bracket(&self) -> Option<usize> {
        let end = self.line_end(self.window.cursor);
        let brackets = ['(', ')', '[', ']', '{', '}'];
        // A selection's cursor can be past the last char.
        let from = self.window.cursor.min(self.last_char(self.window.cursor));
        let at = from + self.buffer_state.text[from..end].find(brackets)?;
        let bytes = self.buffer_state.text.as_bytes();
        let open = bytes[at];
        let (pair, step): (u8, isize) = match open {
            b'(' => (b')', 1),
            b'[' => (b']', 1),
            b'{' => (b'}', 1),
            b')' => (b'(', -1),
            b']' => (b'[', -1),
            _ => (b'{', -1),
        };
        let (mut i, mut depth) = (at, 1usize);
        while depth > 0 {
            i = i.checked_add_signed(step)?;
            let b = *bytes.get(i)?;
            depth += usize::from(b == open);
            depth -= usize::from(b == pair);
        }
        Some(i)
    }

    /// The line above or below, at the column wanted or as far as the
    /// line goes: in normal mode its last char, in insert and visual
    /// mode the end itself, as nvim's `coladvance` allows `one_more`
    /// there, so a selection reaching past a shorter line takes its
    /// newline too.
    pub(crate) fn vertical(&mut self, down: bool) -> Effect {
        let (start, end) = self.drawn_line(self.window.cursor);
        let next = if down {
            (end < self.bound()).then_some(end + 1)
        } else {
            start.checked_sub(1)
        };
        self.keep_want = true;
        let Some(next) = next else { return Effect::Nothing };
        // Insert mode goes up onto the last line of a fold, which opens.
        let start = match self.mode {
            Mode::Insert | Mode::Replace => self.line_start(next),
            _ => self.drawn_line(next).0,
        };
        self.wanted_in(start, self.window.want)
    }

    /// The column `want` of the line at `start`. A selection may end
    /// on its line break.
    pub(crate) fn wanted_in(&mut self, start: usize, want: usize) -> Effect {
        let to = self.at_screen_column(start, want);
        match self.mode {
            Mode::Insert | Mode::Replace | Mode::Visual(_) => self.go(to),
            Mode::Normal | Mode::Window | Mode::Command => self.go_clamped(to),
        }
    }

    /// `to`, then normal mode's clamp; `Moved` if the cursor ended
    /// elsewhere than it began.
    pub(crate) fn go_clamped(&mut self, to: usize) -> Effect {
        let from = self.window.cursor;
        self.window.cursor = to;
        self.clamp();
        moved(self.window.cursor != from)
    }

    pub(crate) const fn go(&mut self, to: usize) -> Effect {
        let from = self.window.cursor;
        self.window.cursor = to;
        moved(to != from)
    }
}

/// The screen cell after `c` drawn at `cell`: a tab reaches the next
/// window tab stop, a wide char two cells on.
///
/// Vim counts in cells where the eye does: `curswant` is a cell, so
/// `j` from a Hangul syllable lands where it looks like it should.
pub const fn next_cell(cell: usize, c: char, tabstop: usize) -> usize {
    match c {
        '\t' => cell / tabstop * tabstop + tabstop,
        // A mark is on the char before it.
        c if cell > 0 && combining(c) => cell,
        c => cell + width(c),
    }
}
