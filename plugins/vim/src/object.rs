//! Text objects: a span around the cursor without a motion. `iw aw
//! iW aW`, the bracket pairs, the quotes, `ip ap`.

use alloc::vec::Vec;

use crate::Vim;
use crate::operator::{Extent, Span};
use crate::word::same_class;

/// Where one step forward landed, as nvim's `inc` tells the three
/// apart: on a char of the same line, on the line's end, which is a
/// place of its own, or on the line after.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Step {
    Char,
    End,
    Line,
}

/// The words a text object takes, by its first and its last char;
/// `at` is the place after them when not `inclusive`.
#[derive(Clone, Copy)]
pub struct Words {
    pub from: usize,
    pub at: usize,
    inclusive: bool,
}

impl Words {
    /// The same, had the walk run into the text's end `at`.
    const fn stopped(self, at: usize) -> Self {
        Self { at, ..self }
    }
}

/// The quotes before and after `col`, or the first pair on the line
/// when none is before it.
fn around(quotes: &[usize], col: usize) -> Option<(usize, usize)> {
    let Some(open) = quotes.iter().rev().find(|q| **q < col) else {
        return Some((*quotes.first()?, *quotes.get(1)?));
    };
    let close = quotes.iter().find(|q| **q > col)?;
    Some((*open, *close))
}

/// The `quote`s in `line`, which starts at `start` in the text; a
/// `\`, as `quoteescape` has it, makes the char after it text.
fn quotes(line: &str, start: usize, quote: char) -> Vec<usize> {
    let mut escaped = false;
    line.char_indices()
        .filter(|&(_, c)| {
            let found = !escaped && c == quote;
            escaped = !escaped && c == '\\';
            found
        })
        .map(|(i, _)| start + i)
        .collect()
}

impl Vim {
    /// The object `kind` around the cursor, `inner` or with what
    /// Vim adds around it, `n` of them.
    pub(crate) fn object_span(
        &mut self,
        inner: bool,
        kind: char,
        n: usize,
    ) -> Option<Span> {
        if let crate::tree::Answer::Ready(answer) = self.tree_answer
            && (answer.is_some() || kind != '<')
        {
            return answer;
        }
        match kind {
            'w' | 'W' => self.word_object(inner, kind == 'W', n),
            '(' | ')' | 'b' => self.bracket_object(inner, b'(', b')', n),
            '[' | ']' => self.bracket_object(inner, b'[', b']', n),
            '{' | '}' | 'B' => self.bracket_object(inner, b'{', b'}', n),
            '<' | '>' => self.bracket_object(inner, b'<', b'>', n),
            '"' | '\'' | '`' => self.quote_object(inner, kind, n),
            'p' => self.paragraph_object(inner, n),
            _ => None,
        }
    }

    /// nvim's `inc`: one char on, a line's end being a place of its
    /// own; `None` past the last line.
    pub(crate) fn inc(&self, at: usize) -> Option<(usize, Step)> {
        if at >= self.buffer_state.text.len() {
            return None;
        }
        if self.buffer_state.text.as_bytes()[at] == b'\n' {
            return (at + 1 < self.buffer_state.text.len())
                .then_some((at + 1, Step::Line));
        }
        let next = self.forward_char(at);
        let step =
            if next == self.line_end(at) { Step::End } else { Step::Char };
        Some((next, step))
    }

    /// nvim's `incl`: `inc`, and over the end of a line that has
    /// chars on it, so a run of blanks holds one newline per line.
    pub(crate) fn incl(&self, at: usize) -> Option<usize> {
        match self.inc(at)? {
            (next, Step::End) => Some(self.inc(next)?.0),
            (next, _) => Some(next),
        }
    }

    /// nvim's `dec`: one char back, a line's end being a place of
    /// its own; `true` when it crossed onto the line before.
    pub(crate) fn dec(&self, at: usize) -> Option<(usize, bool)> {
        let start = self.line_start(at);
        if at > start {
            return Some((self.prev_char(at), false));
        }
        start.checked_sub(1).map(|end| (end, true))
    }

    /// nvim's `decl`: `dec`, and over the end of a line that has
    /// chars on it; `true` when it stopped on a line's end.
    pub(crate) fn decl(&self, at: usize) -> Option<(usize, bool)> {
        let (back, crossed) = self.dec(at)?;
        if crossed && back > self.line_start(back) {
            return self.dec(back);
        }
        Some((back, crossed))
    }

    /// nvim's `cls` is zero: a blank, which a line's end and the
    /// text's end are too.
    pub(crate) fn blank_at(&self, at: usize) -> bool {
        matches!(self.char_at(at), None | Some(' ' | '\t' | '\n'))
    }

    /// nvim's `skip_chars` forward: past the run of chars like the
    /// one at `at`; `None` at the text's end.
    fn past_class(&self, mut at: usize, big: bool) -> Option<usize> {
        let here = self.char_at(at);
        while same_class(big, self.char_at(at), here) {
            at = self.inc(at)?.0;
        }
        Some(at)
    }

    /// Forward over blanks from `at`, stopping on an empty line,
    /// which is a word of its own; `None` at the text's end.
    fn past_blanks(&self, mut at: usize) -> Option<usize> {
        while self.blank_at(at) && !self.empty_line(at) {
            at = self.inc(at)?.0;
        }
        Some(at)
    }

    /// nvim's `back_in_line`: back to the first char of the run like
    /// the one at `at` on its line.
    fn back_in_line(&self, at: usize, big: bool) -> usize {
        let start = self.line_start(at);
        let here = self.char_at(at);
        let mut from = at;
        while from > start
            && same_class(big, self.char_at(self.prev_char(from)), here)
        {
            from = self.prev_char(from);
        }
        from
    }

    /// nvim's `end_word`: the last char of the word at `from`, or of
    /// the next word when `from` is already on a word's end. From a
    /// blank it crosses lines, an empty line ending it.
    fn end_word(&self, from: usize, big: bool) -> Option<usize> {
        let here = self.char_at(from);
        let at = self.inc(from)?.0;
        if !self.blank_at(from) && !same_class(big, self.char_at(at), here) {
            return Some(from);
        }
        let at = self.past_blanks(at)?;
        if self.empty_line(at) {
            return Some(at);
        }
        Some(self.dec(self.past_class(at, big)?)?.0)
    }

    /// nvim's `fwd_word` with `eol`: the start of the next word, but
    /// no further than the end of the line it starts on. `false`
    /// when that end was the text's, which only the last count of an
    /// object may meet.
    fn fwd_word(&self, from: usize, big: bool) -> (usize, bool) {
        let end = self.line_end(from);
        let last_line = end + 1 >= self.buffer_state.text.len();
        let Some((mut at, step)) = self.inc(from) else {
            return (from, false);
        };
        if step != Step::Char {
            return (at, !last_line);
        }
        let here = self.char_at(from);
        let over_word = !self.blank_at(from);
        while at < end && over_word && same_class(big, self.char_at(at), here) {
            at = self.forward_char(at);
        }
        while at < end && self.blank_at(at) {
            at = self.forward_char(at);
        }
        (at, true)
    }

    /// nvim's step back after `fwd_word`: onto the last blank, or
    /// onto the line before when the word starts a line.
    fn one_back(&self, at: usize) -> usize {
        if at == self.line_start(at) {
            return self.decl(at).map_or(at, |(back, _)| back);
        }
        self.prev_char(at)
    }

    /// One count more onto a word object, as nvim's `current_word`
    /// loop takes it: the word after, or the blanks after the word.
    /// The end, and whether the char there belongs to the object.
    fn grown(
        &self,
        at: usize,
        big: bool,
        include: bool,
        left: usize,
    ) -> Option<(usize, bool)> {
        let at = self.incl(at)?;
        if self.blank_at(at) == include {
            return Some((self.end_word(at, big)?, true));
        }
        let (to, ran) = self.fwd_word(at, big);
        if !ran && left > 1 {
            return None;
        }
        if to == self.line_start(to) {
            return Some((to, false));
        }
        Some((self.prev_char(to), true))
    }

    /// One word, or run of blanks, back from `at`.
    fn word_before(
        &self,
        at: usize,
        big: bool,
        inner: bool,
    ) -> Option<(usize, bool)> {
        let at = self.decl(at)?.0;
        if self.blank_at(at) == inner {
            let end = self.word_end_before(at, big)?;
            return Some((self.incl(end).unwrap_or(end), true));
        }
        Some((self.word_begin(at, big)?, true))
    }

    /// nvim's `bck_word` with `stop`: where the word at `from`, or the
    /// one before the blanks there, begins.
    fn word_begin(&self, from: usize, big: bool) -> Option<usize> {
        let mut at = self.dec(from)?.0;
        let like = |at, c| same_class(big, self.char_at(at), c);
        if !self.blank_at(from) && !like(at, self.char_at(from)) {
            return Some(from);
        }
        while self.blank_at(at)
            && !self.empty_line(at)
            && let Some((back, _)) = self.dec(at)
        {
            at = back;
        }
        if self.blank_at(at) {
            return Some(at);
        }
        let word = self.char_at(at);
        while like(at, word)
            && let Some((back, _)) = self.dec(at)
        {
            at = back;
        }
        // The text may begin with it.
        if like(at, word) { Some(at) } else { Some(self.inc(at)?.0) }
    }

    /// nvim's `bckend_word` with `eol`: the end of the word before the
    /// one at `from`, but no further than the line before.
    fn word_end_before(&self, from: usize, big: bool) -> Option<usize> {
        let word = self.char_at(from);
        let (mut at, mut crossed) = self.dec(from)?;
        let mut leaving = !self.blank_at(from);
        let mut passed = |at| {
            leaving &= same_class(big, self.char_at(at), word);
            leaving || self.blank_at(at) && !self.empty_line(at)
        };
        while !crossed
            && passed(at)
            && let Some(back) = self.dec(at)
        {
            (at, crossed) = back;
        }
        Some(at)
    }

    /// nvim's `include_white`: `aw` takes the blanks before it when
    /// it did not end on blanks of its own.
    fn takes_blanks_before(&self, at: usize, inclusive: bool) -> bool {
        !self.blank_at(at) || (!inclusive && at == self.line_start(at))
    }

    /// The start of the blanks before `start` on its line, unless
    /// they are the line's indent, which nvim leaves.
    fn blanks_before(&self, start: usize) -> usize {
        let from = self.back_in_line(self.prev_char(start), false);
        let indent = from <= self.line_start(start);
        if self.blank_at(from) && !indent { from } else { start }
    }

    /// nvim's `current_word`, for an operator and, with the `anchor` of
    /// a selection, for Visual mode. `iw` is the word or the blanks
    /// under the cursor, `aw` the word with the blanks after it, or
    /// those before when none follow; on blanks `aw` is the blanks with
    /// the word after them, which may be lines away. Each further count
    /// takes a word or a run of blanks in turn, and in Visual mode goes
    /// back when the cursor is the low end. `Err` is how far too few of
    /// them took it, where nvim leaves the cursor.
    pub(crate) fn words_around(
        &self,
        anchor: Option<usize>,
        inner: bool,
        big: bool,
        n: usize,
    ) -> Result<Words, Words> {
        let here = self.window.cursor;
        let start = anchor.unwrap_or(here);
        let mut words = Words { from: start, at: here, inclusive: true };
        let mut take_before = false;
        let mut left = n;
        if start == here {
            let from = self.back_in_line(here, big);
            take_before = !inner && !self.blank_at(from);
            words.at = self
                .first_word(from, inner, big)
                .ok_or_else(|| words.stopped(self.bound()))?;
            words.from = from;
            left -= 1;
        }
        let back = anchor.is_some() && words.at < words.from;
        let end = if back { 0 } else { self.bound() };
        while left > 0 {
            (words.at, words.inclusive) = self
                .next_word(words.at, back, (inner, big, left))
                .ok_or_else(|| words.stopped(end))?;
            left -= 1;
        }
        if take_before && self.takes_blanks_before(words.at, words.inclusive) {
            words.from = self.blanks_before(words.from);
        }
        Ok(words)
    }

    /// Where the first of `iw` or `aw` ends, `from` being its start.
    fn first_word(&self, from: usize, inner: bool, big: bool) -> Option<usize> {
        if self.blank_at(from) == inner {
            return Some(self.one_back(self.fwd_word(from, big).0));
        }
        self.end_word(from, big)
    }

    /// One word or run of blanks on from `at`, or `back` from it.
    fn next_word(
        &self,
        at: usize,
        back: bool,
        (inner, big, left): (bool, bool, usize),
    ) -> Option<(usize, bool)> {
        if back {
            return self.word_before(at, big, inner);
        }
        self.grown(at, big, !inner, left)
    }

    /// `from` up to `to`, by the two rules of `:help exclusive`.
    pub(crate) fn exclusive(&self, from: usize, to: usize) -> Span {
        if to <= from || self.line_start(to) != to {
            return (from, to, Extent::Exclusive);
        }
        let kind = if from <= self.first_non_blank(from) {
            Extent::Linewise
        } else {
            Extent::Exclusive
        };
        (from, self.prev_char(to), kind)
    }

    /// `iw` and `aw` for an operator. Too few words leave the cursor
    /// where the walk over them stopped.
    fn word_object(
        &mut self,
        inner: bool,
        big: bool,
        n: usize,
    ) -> Option<Span> {
        let Words { from, at, inclusive } = self
            .words_around(None, inner, big, n)
            .map_err(|far| self.go_clamped(far.at))
            .ok()?;
        if !inclusive {
            return Some(self.exclusive(from, at));
        }
        // A line's end is no char, so an object ending there is empty.
        let to = self.forward_char(at).min(self.line_end(at));
        // On an empty last line the step back lands before the start,
        // and nvim takes what is between the two.
        let (from, to) = if to < from { (at, from) } else { (from, to) };
        Some((from, to, Extent::Inclusive))
    }

    /// The `open`..`close` pair around the cursor, `n` levels out;
    /// with none around it, the next pair forward, at any distance
    /// and across lines, as nvim takes it.
    fn bracket_object(
        &self,
        inner: bool,
        open: u8,
        close: u8,
        n: usize,
    ) -> Option<Span> {
        // A `close` under the cursor pairs with its own opener, so
        // the search back starts before it.
        let back =
            match self.buffer_state.text.as_bytes().get(self.window.cursor) {
                Some(byte) if *byte == close => {
                    self.window.cursor.checked_sub(1)
                }
                _ => Some(self.window.cursor),
            };
        let mut start = back
            .and_then(|at| self.opener_before(at, open, close))
            .or_else(|| self.opener_after(self.window.cursor, open, close))?;
        for _ in 1..n {
            let out = start.checked_sub(1)?;
            start = self.opener_before(out, open, close)?;
        }
        let end = self.closer_after(start, open, close)?;
        if !inner {
            return Some((start, end + 1, Extent::Exclusive));
        }
        Some(self.inner_block(start + 1, end))
    }

    /// The inside of the pair whose opener ends at `from` and whose
    /// closer is at `end`. A closer with nothing but blanks before
    /// it on its line ends the object at the end of the line above,
    /// so that newline stays; when the opener ends its line too, the
    /// lines between them are the object, and nothing between them
    /// is no object at all.
    pub(crate) fn inner_block(&self, from: usize, end: usize) -> Span {
        let line = self.line_start(end);
        let alone = self.first_non_blank(end) == end && line > from;
        let to = if alone { line - 1 } else { end };
        let own_lines =
            alone && self.buffer_state.text[from..].starts_with('\n');
        let from = from + usize::from(own_lines);
        if own_lines && from <= to {
            return (from, to, Extent::Linewise);
        }
        (from, to.max(from), Extent::Exclusive)
    }

    /// The `open` before `at` that no `close` between answers.
    pub(crate) fn opener_before(
        &self,
        at: usize,
        open: u8,
        close: u8,
    ) -> Option<usize> {
        let bytes = self.buffer_state.text.as_bytes();
        let mut at = at;
        let mut depth = 0usize;
        while *bytes.get(at)? != open || depth > 0 {
            depth += usize::from(bytes[at] == close);
            depth = depth.saturating_sub(usize::from(bytes[at] == open));
            at = at.checked_sub(1)?;
        }
        Some(at)
    }

    /// The first `open` past `at`, however far, that no `close` between
    /// answers.
    pub(crate) fn opener_after(
        &self,
        at: usize,
        open: u8,
        close: u8,
    ) -> Option<usize> {
        let bytes = self.buffer_state.text.as_bytes();
        let mut depth = 0_usize;
        let next = |byte: &u8| {
            let found = *byte == open && depth == 0;
            depth += usize::from(*byte == close);
            depth -= usize::from(*byte == open && !found);
            found
        };
        Some(at + 1 + bytes.get(at + 1..)?.iter().position(next)?)
    }

    /// The `close` answering the `open` at `start`.
    pub(crate) fn closer_after(
        &self,
        start: usize,
        open: u8,
        close: u8,
    ) -> Option<usize> {
        let bytes = self.buffer_state.text.as_bytes();
        let mut at = start + 1;
        let mut depth = 1usize;
        while depth > 0 {
            let b = *bytes.get(at)?;
            depth += usize::from(b == open);
            depth -= usize::from(b == close);
            at += 1;
        }
        Some(at - 1)
    }

    /// The quoted text the cursor is in, else between the quotes
    /// before and after it, else the first pair after it.
    ///
    /// `i` with a count of its own takes the quotes too; `a` takes
    /// them and the blanks after them, or before when none.
    fn quote_object(&self, inner: bool, quote: char, n: usize) -> Option<Span> {
        let (start, end) = (
            self.line_start(self.window.cursor),
            self.line_end(self.window.cursor),
        );
        let quotes = quotes(&self.buffer_state.text[start..end], start, quote);
        let col = self.window.cursor;
        let inside = quotes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[a, b]| (*a, *b))
            .find(|(a, b)| *a <= col && col <= *b);
        let (open, close) = inside.or_else(|| around(&quotes, col))?;
        let (from, to) = match (inner, n) {
            (true, 1) => (open + 1, close),
            (true, _) => (open, close + 1),
            _ => self.with_blanks(start, end, open, close + 1),
        };
        Some((from, to, Extent::Exclusive))
    }

    /// `from..to` with the blanks after it on the line, or those
    /// before it when none follow.
    fn with_blanks(
        &self,
        start: usize,
        end: usize,
        from: usize,
        to: usize,
    ) -> (usize, usize) {
        let bytes = self.buffer_state.text.as_bytes();
        let blank = |i: usize| i < end && matches!(bytes[i], b' ' | b'\t');
        let mut after = to;
        while blank(after) {
            after += 1;
        }
        if after > to {
            return (from, after);
        }
        let mut before = from;
        while before > start && blank(before - 1) {
            before -= 1;
        }
        (before, to)
    }

    /// nvim's `linewhite`: the line holds nothing but blanks.
    fn blank_line(&self, line: usize) -> bool {
        self.line_at(line)
            .is_some_and(|s| self.first_non_blank(s) == self.line_end(s))
    }

    /// The first line of the run of `blank` lines `line` is in.
    fn run_start(&self, mut line: usize, blank: bool) -> usize {
        while line > 0 && self.blank_line(line - 1) == blank {
            line -= 1;
        }
        line
    }

    /// The last line of the run of `blank` lines `line` is in.
    fn run_end(&self, mut line: usize, blank: bool) -> usize {
        let count = self.line_count();
        while line + 1 < count && self.blank_line(line + 1) == blank {
            line += 1;
        }
        line
    }

    /// `ip`: the run of lines like the cursor's, blank or not; `ap`
    /// adds the run after. A count takes one run more for each `ip`,
    /// two for each `ap`, and lines that run out before it does make
    /// no object. Only the blank lines after the last text may be
    /// missing: `ap` from text then takes those before it, if any.
    pub(crate) fn paragraph_object(
        &self,
        inner: bool,
        n: usize,
    ) -> Option<Span> {
        let here = self.position().0;
        let blank = self.blank_line(here);
        let first = self.run_start(here, blank);
        let last = self.run_end(here, blank);
        let runs = if inner { n } else { n.saturating_mul(2) };
        if let Some(end) = self.grown_runs(last, blank, runs) {
            return self.line_span(first, end);
        }
        if inner || blank {
            return None;
        }
        let end = self.grown_runs(last, blank, runs - 1)?;
        let before = first.checked_sub(1);
        let first = before.map_or(first, |line| self.run_start(line, true));
        self.line_span(first, end)
    }

    /// The line `runs` more runs end on from `line`, up or down, the
    /// rest of its own run being the first, and how many of them the
    /// text had no lines for.
    pub(crate) fn past_runs(
        &self,
        mut line: usize,
        up: bool,
        runs: usize,
    ) -> (usize, usize) {
        let edge = if up { 0 } else { self.line_count() - 1 };
        let mut left = runs;
        while left > 0 && line != edge {
            line = self.past_run(line, up);
            left -= 1;
        }
        (line, left)
    }

    /// The far end of the run the line above or below `line` is in.
    fn past_run(&self, line: usize, up: bool) -> usize {
        if up {
            let next = line - 1;
            return self.run_start(next, self.blank_line(next));
        }
        let next = line + 1;
        self.run_end(next, self.blank_line(next))
    }

    /// The last line after `runs - 1` runs more, blank and not in
    /// turn, past the run ending at `last`; `None` when the lines
    /// run out before the runs do.
    fn grown_runs(
        &self,
        last: usize,
        kind: bool,
        runs: usize,
    ) -> Option<usize> {
        let (mut last, mut kind, mut left) = (last, kind, runs);
        while left > 1 && last + 1 < self.line_count() {
            kind = !kind;
            last = self.run_end(last + 1, kind);
            left -= 1;
        }
        (left == 1).then_some(last)
    }

    /// Lines `first` through `last` as a span: from the first's
    /// start to the last's end.
    fn line_span(&self, first: usize, last: usize) -> Option<Span> {
        let from = self.line_at(first)?;
        let to = self.line_end(self.line_at(last)?);
        Some((from, to, Extent::Linewise))
    }
}
