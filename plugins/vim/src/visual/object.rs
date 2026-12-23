//! Text objects joined to a selection, as nvim's `current_word`,
//! `current_quote` and `current_block` have them there. An operator's
//! own, with no selection, are in the text objects' module.

use super::Visual;
use crate::word::same_class;
use crate::{Effect, Mode, Vim};

/// The next `quote` of `line` from `at` on; `\` hides the char after
/// it when `escapes`.
fn quote_from(
    line: &[u8],
    mut at: usize,
    quote: u8,
    escapes: bool,
) -> Option<usize> {
    while *line.get(at)? != quote {
        at += 1 + usize::from(escapes && line[at] == b'\\');
    }
    Some(at)
}

/// The `quote` before `at`, or the line's start.
fn quote_back(line: &[u8], mut at: usize, quote: u8, escapes: bool) -> usize {
    while at > 0 {
        at -= 1;
        let hidden = line[..at].iter().rev().take_while(|b| **b == b'\\');
        let hidden = if escapes { hidden.count() } else { 0 };
        if hidden % 2 == 1 {
            at -= hidden;
        } else if line[at] == quote {
            break;
        }
    }
    at
}

/// The pair from the line's start on that holds `at`.
fn pair_around(line: &[u8], at: usize, quote: u8) -> Option<(usize, usize)> {
    let mut open = 0;
    loop {
        open = quote_from(line, open, quote, false)?;
        let close = quote_from(line, open + 1, quote, true)?;
        if open > at {
            return None;
        }
        if at <= close {
            return Some((open, close));
        }
        open = close + 1;
    }
}

/// A selection on one line of `line`, by its ends.
struct Selected<'a> {
    line: &'a [u8],
    anchor: usize,
    cursor: usize,
}

impl Selected<'_> {
    const fn is_one(&self) -> bool {
        self.anchor == self.cursor
    }

    const fn forward(&self) -> bool {
        self.anchor < self.cursor
    }

    fn ends(&self) -> (usize, usize) {
        (self.anchor.min(self.cursor), self.anchor.max(self.cursor))
    }

    /// It is what `i"` selects: a quote stands on either side.
    fn is_inside(&self, quote: u8) -> bool {
        let (lo, hi) = self.ends();
        !self.is_one()
            && lo > 0
            && self.line[lo - 1] == quote
            && self.line.get(hi + 1) == Some(&quote)
    }

    fn holds(&self, quote: u8) -> bool {
        let (lo, hi) = self.ends();
        self.line[lo..].iter().take(hi + 1 - lo).any(|b| *b == quote)
    }

    /// The quotes of the pair it takes next.
    fn pair(&self, quote: u8) -> Option<(usize, usize)> {
        let (line, at) = (self.line, self.cursor);
        let on = line.get(at) == Some(&quote);
        match (self.is_one(), on) {
            (true, false) => {
                let open = Some(quote_back(line, at, quote, true))
                    .filter(|open| line.get(*open) == Some(&quote))
                    .or_else(|| quote_from(line, at, quote, false))?;
                Some((open, quote_from(line, open + 1, quote, true)?))
            }
            (true, true) => pair_around(line, at, quote),
            (false, false) if self.forward() => {
                pair_around(line, quote_from(line, at, quote, false)?, quote)
            }
            (false, false) => {
                pair_around(line, quote_back(line, at, quote, false), quote)
            }
            (false, true) if self.forward() => {
                let open = quote_from(line, at + 1, quote, false)?;
                let close = quote_from(line, open + 1, quote, true);
                // With one quote more, the cursor was on an opening one.
                Some(close.map_or((at, open), |close| (open, close)))
            }
            (false, true) => {
                let close = Some(quote_back(line, at, quote, false))
                    .filter(|close| line[*close] == quote)?;
                let open = quote_back(line, close, quote, true);
                let pair = Some((open, close));
                pair.filter(|_| line[open] == quote).or(Some((close, at)))
            }
        }
    }
}

/// `open..=close` with the blanks after it, or those before it when
/// none follow.
fn with_blanks(line: &[u8], (open, close): (usize, usize)) -> (usize, usize) {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t');
    let after = line[close + 1..].iter().take_while(blank).count();
    if after > 0 {
        return (open, close + after);
    }
    (open - line[..open].iter().rev().take_while(blank).count(), close)
}

impl Vim {
    /// `i"` and `a"` in a selection: its anchor and its cursor then.
    /// `None` over more lines than one, or with no pair to take.
    pub(super) fn quotes_selected(
        &self,
        inner: bool,
        quote: char,
        n: usize,
    ) -> Option<(usize, usize)> {
        let quote = u8::try_from(quote).ok()?;
        let start = self.line_start(self.window.cursor);
        let end = self.line_end(start);
        if !(start..=end).contains(&self.window.anchor) {
            return None;
        }
        let old = Selected {
            line: &self.buffer_state.text.as_bytes()[start..end],
            anchor: self.window.anchor - start,
            cursor: self.window.cursor - start,
        };
        let (mut open, mut close) = old.pair(quote)?;
        if !inner {
            (open, close) = with_blanks(old.line, (open, close));
        }
        // A second `i"` takes the quotes too, as a count does.
        let whole = !inner || n > 1 || old.is_inside(quote);
        if !whole {
            open += 1;
            // A lone quote may stand first on the line.
            close = self.prev_char(start + close).max(start) - start;
        }
        // The far end stays, unless it was inside the quotes.
        let beside = if old.forward() {
            old.anchor.checked_sub(1)
        } else {
            Some(old.anchor + 1)
        };
        let beside = beside.and_then(|at| old.line.get(at));
        let stays = !old.is_inside(quote)
            && (old.holds(quote) || beside == Some(&quote));
        let (anchor, cursor) = match (old.is_one(), old.forward()) {
            (false, _) if stays && old.forward() => (old.anchor, close),
            (false, _) if stays => (old.anchor, open),
            (true, _) | (_, true) => (open, close),
            _ => (close, open),
        };
        Some((start + anchor, start + cursor))
    }

    /// `i(` and `a(` in a selection: the first and the last char of
    /// the pair around its low end, or of the next one. An inside no
    /// larger than what is selected gives way to the pair around it.
    pub(super) fn block_selected(
        &self,
        inner: bool,
        (open, close): (u8, u8),
        n: usize,
    ) -> Option<(usize, usize)> {
        let (lo, hi) = self.ends();
        let bytes = self.buffer_state.text.as_bytes();
        let on = lo == hi && bytes.get(lo) == Some(&open);
        let at = lo + usize::from(on);
        let before =
            |at: usize| self.opener_before(at.checked_sub(1)?, open, close);
        let after = |at: usize| self.opener_after(at, open, close);
        let mut start = match before(at) {
            Some(first) => (1..n).try_fold(first, |at, _| before(at))?,
            None => (0..n).try_fold(at, |at, _| after(at))?,
        };
        let end = |start| self.closer_after(start, open, close);
        if !inner {
            return Some((start, end(start)?));
        }
        let (mut from, mut last, mut broken) =
            self.between(start, end(start)?)?;
        while lo <= from && last <= hi && from != last {
            start = before(self.decl(lo)?.0)?;
            (from, last, broken) = self.between(start, end(start)?)?;
        }
        let past = broken && self.char_at(last) != Some('\n');
        Some((from, if past { self.forward_char(last) } else { last }))
    }

    /// The first and last char between `start` and `end`, and whether
    /// `end` has only blanks before it: they and the line break then
    /// are not its. `None` with nothing between them.
    fn between(
        &self,
        start: usize,
        end: usize,
    ) -> Option<(usize, usize, bool)> {
        let from = self.incl(start)?;
        if from == end {
            return None;
        }
        let mut broken = end == self.line_start(end);
        let mut last = self.decl(end)?.0;
        while last < self.first_non_blank(last) {
            broken = true;
            last = self.decl(last)?.0;
        }
        Some((from, last, broken))
    }

    /// `iw` and `aw`. On one char that is the word there. Any more and
    /// the cursor goes on, or back when it is the low end, `n` words or
    /// runs of blanks. As nvim, too few take it to the end of the text.
    pub(super) fn extend_words(
        &mut self,
        inner: bool,
        big: bool,
        n: usize,
    ) -> Effect {
        let (anchor, cursor) = (self.window.anchor, self.window.cursor);
        let back = cursor < anchor;
        let mut steps = (1..=n).rev();
        let from_anchor = |to| (anchor, to);
        let ends = if anchor == cursor {
            self.word_at(inner, big, n)
        } else if back {
            let step = |at, _| self.word_before(at, big, inner);
            steps.try_fold(cursor, step).map(from_anchor)
        } else {
            let step = |at, left| Some(self.grown(at, big, !inner, left)?.0);
            steps.try_fold(cursor, step).map(from_anchor)
        };
        let far = if back { 0 } else { self.bound() };
        let Some(ends) = ends else {
            self.ring();
            return self.go(far);
        };
        if self.mode == Mode::Visual(Visual::Line) {
            self.mode = Mode::Visual(Visual::Char);
        }
        (self.window.anchor, self.window.cursor) = ends;
        Effect::Moved
    }

    /// The first and the last char of the word under the cursor. From
    /// an empty last line it lies behind, and nvim leaves the anchor.
    fn word_at(
        &self,
        inner: bool,
        big: bool,
        n: usize,
    ) -> Option<(usize, usize)> {
        let at = self.window.cursor;
        let (from, to, _) = self.word_object(inner, big, n)?;
        if from < at && self.empty_line(at) {
            return Some((at, from));
        }
        Some((from, if to > from { self.prev_char(to) } else { from }))
    }

    /// One word, or run of blanks, back from `at`.
    fn word_before(&self, at: usize, big: bool, inner: bool) -> Option<usize> {
        let at = self.decl(at)?.0;
        if self.blank_at(at) == inner {
            let end = self.word_end_before(at, big)?;
            return Some(self.incl(end).unwrap_or(end));
        }
        self.word_begin(at, big)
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
}
