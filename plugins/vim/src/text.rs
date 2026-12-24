//! The text of a Buffer, and what was last counted in it.
//!
//! An editor that waits for a key asks where its cursor is on every turn.
//! In a large text that is a walk over all of it, so the answer is kept
//! until the text changes.

use alloc::string::String;
use core::cell::Cell;
use core::ops::{Deref, DerefMut};

#[cfg(test)]
mod tests;

#[derive(Debug, Default)]
pub struct Text {
    held: String,
    /// The last byte asked for, with its line and column.
    place: Cell<Option<(usize, (usize, usize))>>,
    /// The lines last asked for, and the byte each starts at: a window
    /// asks for its top and its cursor, and several may show one text.
    lines: Cell<[(usize, usize); 16]>,
    #[cfg(test)]
    pub walks: Cell<usize>,
}

impl Text {
    /// The line and the column, in chars, of the byte `at`.
    pub fn place(&self, at: usize) -> (usize, usize) {
        if let Some((_, place)) = self.place.get().filter(|held| held.0 == at) {
            return place;
        }
        #[cfg(test)]
        self.walked();
        let before = &self.held[..at];
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        let place = (before.matches('\n').count(), column);
        self.place.set(Some((at, place)));
        place
    }

    /// The byte where line `n` starts, if there are so many.
    pub fn line(&self, n: usize) -> Option<usize> {
        let mut lines = self.lines.get();
        if let Some(&(_, at)) = lines.iter().find(|held| held.0 == n) {
            return Some(at);
        }
        #[cfg(test)]
        self.walked();
        let mut at = 0;
        for _ in 0..n {
            at += self.held[at..].find('\n')? + 1;
        }
        lines.rotate_right(1);
        lines[0] = (n, at);
        self.lines.set(lines);
        Some(at)
    }

    #[cfg(test)]
    pub fn walked(&self) {
        self.walks.set(self.walks.get() + 1);
    }
}

impl Deref for Text {
    type Target = String;

    fn deref(&self) -> &String {
        &self.held
    }
}

/// Whoever may change the text makes it forget what was counted.
impl DerefMut for Text {
    fn deref_mut(&mut self) -> &mut String {
        self.place.set(None);
        self.lines.set(Default::default());
        &mut self.held
    }
}
