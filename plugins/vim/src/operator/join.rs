//! `J` and `gJ`: lines made one.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Effect, Vim, edited};

impl Vim {
    /// `J`: `n` lines (at least two) made one, a space between unless
    /// the next starts with `)` or the line ends in a blank. `gJ` is
    /// not `spaced`: it takes the line breaks and nothing else.
    ///
    /// One minimal edit per seam, its own `\n` and the next line's
    /// leading blanks replaced by the gap: no edit ever retypes a
    /// line's own content, so a mark within one is never taken by
    /// this, `moved`'s merge arm finding it afresh where its line
    /// now begins, `3J`'s middle lines among them.
    pub(crate) fn join(&mut self, n: usize, spaced: bool) -> Effect {
        if self.fixed {
            return self.nothing_changed();
        }
        let line = self.position().0;
        let joins = (n.max(2) - 1).min(self.line_count() - 1 - line);
        if joins == 0 && n > 2 {
            // As nvim, a count past the last line is cut, not refused.
            return Effect::Nothing;
        }
        if joins == 0 {
            return self.declined();
        }
        let start = self.line_start(self.window.cursor);
        let mut edits = Vec::new();
        let mut seam = start;
        for i in 0..joins {
            let at = self.line_end(start);
            let next = at + 1;
            let end = self.line_end(next);
            let out = &self.buffer_state.text[start..at];
            let line = &self.buffer_state.text[next..end];
            let (blanks, text) = seam_of(out, line, spaced);
            let (len, text) = (1 + blanks, String::from(text));
            self.swap(at, len, &text);
            seam = at;
            edits.push(edited(at, len, text, i > 0));
        }
        self.window.cursor = seam;
        self.clamp();
        self.joining = false;
        Effect::Edits(edits)
    }
}

/// The blanks that go from the start of `line`, and what comes between
/// it and `out`.
fn seam_of(out: &str, line: &str, spaced: bool) -> (usize, &'static str) {
    if !spaced {
        return (0, "");
    }
    let piece = line.trim_start_matches([' ', '\t']);
    (line.len() - piece.len(), gap(out, piece))
}

/// What `J` puts between `out` and `piece`: one space, or nothing
/// before an empty piece or a `)`, or after an empty line or a
/// trailing blank.
pub(super) fn gap(out: &str, piece: &str) -> &'static str {
    let none = out.is_empty()
        || piece.is_empty()
        || piece.starts_with(')')
        || out.ends_with([' ', '\t']);
    if none { "" } else { " " }
}
