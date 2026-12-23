//! Kept folds follow the edits of one change until the next scan.
//!
//! A fold covers whole lines, so only its marker is moved by bytes.
//! Its first line is the marker's, its last line is counted, and both
//! ends are read off the line starts of the text the change left.

use super::{Candidate, State};
use crate::marks::line_of;
use crate::{Edit, Place, Pos, Vim, WindowState, counted};
use alloc::vec::Vec;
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
    /// `starts` are the line starts before `edit`.
    pub fn new(edit: &'a Edit, starts: &[usize]) -> Self {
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
        let ends = if lines && from < to && taken == put {
            let now = edit.text.match_indices('\n').map(|(at, _)| from + at);
            let was = starts[first + 1..=end].iter().map(|next| next - 1);
            was.zip(now).chain([(to, from + edit.text.len())]).collect()
        } else {
            Vec::new()
        };
        Self { edit, first, taken, put, apart, ends }
    }

    pub(super) const fn edit(&self) -> &'a Edit {
        self.edit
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

/// The marker's byte after every edit, or none if one of them took it.
pub fn marker(at: usize, edits: &[Moved<'_>]) -> Option<usize> {
    edits.iter().try_fold(at, |at, edit| edit.byte(at))
}

/// Moves `fold` over `edits` onto the lines they left. False if one of
/// them took its marker.
pub fn lines(
    fold: &mut Candidate,
    edits: &[Moved<'_>],
    (starts, length): Index<'_>,
) -> bool {
    let Some(marker) = marker(fold.marker, edits) else { return false };
    let first = line_of(starts, marker);
    let last = counted(fold.range.line + fold.range.lines) - 1;
    let last = edits.iter().fold(last, |line, edit| edit.last_line(line));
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
    pub(crate) fn move_folds(&mut self, edits: &[Moved<'_>]) {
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
        edits: &[Moved<'_>],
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
