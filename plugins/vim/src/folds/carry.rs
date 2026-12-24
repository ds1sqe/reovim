//! Kept folds follow the edits of one change until the next scan.
//!
//! A fold covers whole lines, so only its marker is moved by bytes.
//! Its first line is the marker's, its last line is counted, and both
//! ends are read off the line starts of the text the change left.

use super::{Candidate, State};
use crate::marks::line_of;
use crate::{Edit, Place, Pos, Vim, WindowState, counted};
use alloc::vec::Vec;
use core::ops::Range;
use reovim_kernel_interface::Rd;

#[cfg(test)]
mod tests;

/// An edit with the lines it changed, counted before it was made.
#[derive(Debug)]
pub struct Moved<'a> {
    edit: &'a Edit,
    /// The line the edit begins on.
    first: usize,
    /// How many newlines it took and put.
    taken: usize,
    put: usize,
    /// Whether it begins at the start of a line.
    above: bool,
    /// The lines it took, and those it put for them.
    block: (Range<usize>, Range<usize>),
    /// Whether what it left of its last line is a line of its own.
    apart: bool,
    /// Where each line it rewrote ended, and ends now, when it left as
    /// many as it took. Part of one line put anew is not a rewrite: a
    /// marker in it is gone.
    ends: Vec<(usize, usize)>,
}

/// The lines of a text: where each starts, and the text's length.
type Index<'a> = (&'a [usize], usize);

impl<'a> Moved<'a> {
    /// `starts` are the line starts before `edit`, over `length` bytes.
    pub fn new(edit: &'a Edit, (starts, length): Index<'_>) -> Self {
        let from = counted(edit.at);
        let to = from + counted(edit.len);
        let (first, end) = (line_of(starts, from), line_of(starts, to));
        let apart = if edit.text.is_empty() {
            starts[first] == from
        } else {
            edit.text.ends_with('\n')
        };
        let put = edit.text.matches('\n').count();
        let taken = end - first;
        let lines = taken > 0 || starts[first] == from;
        let rewrote = if lines && from < to && taken == put {
            let now = edit.text.match_indices('\n').map(|(at, _)| from + at);
            let was = starts[first + 1..=end].iter().map(|next| next - 1);
            was.zip(now).chain([(to, from + edit.text.len())]).collect()
        } else {
            Vec::new()
        };
        let above = starts[first] == from;
        let end_of =
            |line: usize| starts.get(line + 1).map_or(length, |next| next - 1);
        let below = (from, to) == (end_of(first), end_of(end))
            && (edit.text.is_empty() || edit.text.starts_with('\n'));
        let (skipped, more) = if above && apart && starts[end] == to {
            (0, 0)
        } else if below {
            (1, 0)
        } else {
            (0, 1)
        };
        let block = first + skipped;
        let block = (block..block + taken + more, block..block + put + more);
        Self { edit, first, taken, put, above, block, apart, ends: rewrote }
    }

    /// The lines it put between or around those that were there, as
    /// `from..to` after it: none where it wrote over text.
    fn new_lines(&self) -> (usize, usize) {
        let (was, now) = &self.block;
        if self.edit.len > 0 {
            return (now.start, now.start);
        }
        if was.is_empty() {
            return (now.start, now.end);
        }
        // What was on the line is on the last one now, or on both.
        (now.start + usize::from(!self.above), now.end - 1)
    }

    /// Where a run of lines that began at `line` begins now, and with
    /// `end` where one that ended there ends. Lines it did not rewrite
    /// one by one stay in the run only where the run held them all.
    const fn edge(&self, line: usize, end: bool) -> usize {
        let (was, now) = &self.block;
        if line <= was.start {
            line
        } else if line >= was.end {
            line - self.taken + self.put
        } else if self.taken == self.put {
            line
        } else if end {
            now.start
        } else {
            now.end
        }
    }

    const fn run(&self, (from, to): (usize, usize)) -> (usize, usize) {
        (self.edge(from, false), self.edge(to, true))
    }

    /// The byte `at` after the edit, or none if the edit took it. On a
    /// line it rewrote, a byte stays as far from the end: an indent or a
    /// case that changed leaves a fold's marker where the text has it.
    fn byte(&self, at: usize) -> Option<usize> {
        let from = counted(self.edit.at);
        let to = from + counted(self.edit.len);
        if at < from {
            return Some(at);
        }
        if at >= to {
            return Some(at - (to - from) + self.edit.text.len());
        }
        let line = self.ends.partition_point(|(was, _)| *was < at);
        let (was, now) = self.ends.get(line)?;
        let start = line.checked_sub(1).map_or(from, |i| self.ends[i].1 + 1);
        now.checked_sub(was - at).filter(|&at| {
            at >= start && self.edit.text.is_char_boundary(at - from)
        })
    }

    /// A fold's last line after the edit.
    fn last_line(&self, line: usize) -> usize {
        if line < self.first {
            return line;
        }
        if line >= self.first + self.taken {
            return line - self.taken + self.put;
        }
        line.min((self.first + self.put).saturating_sub(self.apart.into()))
    }
}

/// The edits of one change, in the order they were made.
#[derive(Debug)]
pub struct Carried<'a> {
    edits: Vec<Moved<'a>>,
    /// Only for edits that run from the bottom up: the lines and the
    /// bytes that each edit and all after it took and put.
    totals: Vec<Total>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Total {
    lines: (usize, usize),
    bytes: (usize, usize),
}

impl<'a> Carried<'a> {
    pub fn new(edits: Vec<Moved<'a>>) -> Self {
        let below = |pair: &[Moved<'_>]| {
            pair[1].edit.at + pair[1].edit.len <= pair[0].edit.at
        };
        if !edits.windows(2).all(below) {
            return Self { edits, totals: Vec::new() };
        }
        let mut sum = Total::default();
        let mut totals: Vec<_> = edits
            .iter()
            .rev()
            .map(|edit| {
                sum.lines.0 += edit.taken;
                sum.lines.1 += edit.put;
                sum.bytes.0 += counted(edit.edit.len);
                sum.bytes.1 += edit.edit.text.len();
                sum
            })
            .collect();
        totals.reverse();
        Self { edits, totals }
    }

    /// Whether they belong to the undo step of the change before them.
    pub(super) fn go_on(&self) -> bool {
        self.edits.first().is_some_and(|edit| edit.edit.join)
    }

    /// The edit, if there is only one.
    pub(super) const fn only(&self) -> Option<&'a Edit> {
        let [only] = self.edits.as_slice() else { return None };
        Some(only.edit)
    }

    /// The marker's byte after every edit, or none if one of them took it.
    pub(super) fn marker(&self, at: usize) -> Option<usize> {
        if self.totals.is_empty() {
            return self.edits.iter().try_fold(at, |at, edit| edit.byte(at));
        }
        // All edits before this one are below the marker, all after it
        // are above.
        let near = self.edits.partition_point(|e| counted(e.edit.at) > at);
        let Some(edit) = self.edits.get(near) else { return Some(at) };
        let (taken, put) = self.total(near + 1).bytes;
        Some(edit.byte(at)? + put - taken)
    }

    /// A fold's last line after every edit.
    fn last_line(&self, mut line: usize) -> usize {
        if self.totals.is_empty() {
            let edits = self.edits.iter();
            return edits.fold(line, |line, edit| edit.last_line(line));
        }
        let mut near = self.edits.partition_point(|edit| edit.first > line);
        while let Some(edit) = self.edits.get(near)
            && line < edit.first + edit.taken
        {
            line = edit.last_line(line);
            near += 1;
        }
        let (taken, put) = self.total(near).lines;
        line + put - taken
    }

    /// The lines `from..to` after every edit; none where all are gone.
    pub(super) fn run(
        &self,
        (from, to): (usize, usize),
    ) -> Option<(usize, usize)> {
        let (from, to) = (self.edge(from, false), self.edge(to, true));
        (from < to).then_some((from, to))
    }

    fn edge(&self, mut line: usize, end: bool) -> usize {
        if self.totals.is_empty() {
            let edits = self.edits.iter();
            return edits.fold(line, |line, edit| edit.edge(line, end));
        }
        let mut near = self.edits.partition_point(|edit| edit.first >= line);
        while let Some(edit) = self.edits.get(near)
            && line <= edit.first + edit.taken + 1
        {
            line = edit.edge(line, end);
            near += 1;
        }
        let (taken, put) = self.total(near).lines;
        line + put - taken
    }

    /// The lines the edits put, none of them there before.
    pub(super) fn new_lines(
        &self,
    ) -> impl Iterator<Item = (usize, usize)> + '_ {
        let each = self.edits.iter().enumerate();
        let each = each.map(|(at, edit)| (at + 1, edit.new_lines()));
        each.filter(|(_, (from, to))| from < to)
            .map(|(after, lines)| self.since(after, lines))
    }

    /// The lines `from..to` of the text that edit `after` found, now.
    fn since(
        &self,
        after: usize,
        (from, to): (usize, usize),
    ) -> (usize, usize) {
        if self.totals.is_empty() {
            let later = self.edits[after..].iter();
            return later.fold((from, to), |lines, edit| edit.run(lines));
        }
        let (taken, put) = self.total(after).lines;
        (from + put - taken, to + put - taken)
    }

    fn total(&self, from: usize) -> Total {
        self.totals.get(from).copied().unwrap_or_default()
    }
}

/// Moves `fold` over `edits` onto the lines they left. False if one of
/// them took its marker.
pub fn lines(
    fold: &mut Candidate,
    edits: &Carried<'_>,
    (starts, length): Index<'_>,
) -> bool {
    let Some(marker) = edits.marker(fold.marker) else { return false };
    let first = line_of(starts, marker);
    let last = counted(fold.range.line + fold.range.lines) - 1;
    let last = edits.last_line(last);
    fold.marker = marker;
    fold.range.from = starts[first] as u64;
    fold.range.to = starts.get(last + 1).copied().unwrap_or(length) as u64;
    fold.range.line = first as u64;
    fold.range.lines = (last - first + 1) as u64;
    true
}

impl Vim {
    /// The folds of every window on this Buffer, moved once by all
    /// the edits of a change.
    pub(crate) fn move_folds(&mut self, edits: &Carried<'_>) {
        let state = &self.buffer_state;
        let lines = state.marks.lines();
        for window in self.windows.values_mut() {
            window.fold_edits(self.window.buffer, &state.text, edits, lines);
        }
        let options = &self.window.view_options;
        self.window.folds.edited(&state.text, edits, lines, options);
    }
}

impl WindowState {
    pub(crate) fn fold_edits(
        &mut self,
        buffer: Option<Rd>,
        text: &str,
        edits: &Carried<'_>,
        lines: Index<'_>,
    ) {
        if self.buffer == buffer {
            self.folds.edited(text, edits, lines, &self.view_options);
        }
        if let Some(place) = buffer.and_then(|rd| self.remembered.get_mut(&rd))
        {
            place.folds.edited(text, edits, lines, &place.options);
        }
    }

    /// Takes the view kept for `buffer`: its options and folds at once,
    /// its cursor and top line for the caller; new folds if there is
    /// none, or if `wanted` is false. It is not left behind, since a kept
    /// view follows edits only while its Buffer is not the one shown.
    pub(crate) fn recall(
        &mut self,
        buffer: Rd,
        wanted: bool,
    ) -> Option<(Pos, usize)> {
        let place = self.remembered.remove(&buffer).filter(|_| wanted);
        let Some(Place { cursor, top, options, folds }) = place else {
            self.folds.restore(State::default());
            return None;
        };
        self.view_options = options;
        self.folds.restore(folds);
        Some((cursor, top))
    }

    /// After a refused rebind to what `old` shows, which may have loaded
    /// other bytes: they moved the folds of `old`, not the ones saved
    /// here. Whether `old` shows this window's own Buffer.
    pub(crate) fn reclaimed(&mut self, old: &Self) -> bool {
        if old.buffer == self.buffer {
            self.folds.restore(old.folds.clone());
            return true;
        }
        let kept = old.buffer.and_then(|rd| self.remembered.get_mut(&rd));
        if let Some(place) = kept {
            place.folds = State::default();
        }
        false
    }
}
