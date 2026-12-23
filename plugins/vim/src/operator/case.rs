//! The operators that change letters where they stand: `gu`, `gU`, `g~`
//! and `g?`.

use alloc::string::String;

use super::{Extent, Operator, Span};
use crate::{Effect, Vim};

impl Vim {
    /// As nvim, from a line's first char to it (`gU0`) is the line, or
    /// on the first line that char.
    fn end_of_nothing(&self, from: usize) -> usize {
        if from == 0 { self.append_at() } else { self.line_end(from) }
    }

    /// `gu`, `gU`, `g~`, `g?` over `span`, the cursor where it began. Whole
    /// lines keep their newlines, so an empty one has nothing to change.
    pub(super) fn recased(
        &mut self,
        op: Operator,
        (from, to, kind): Span,
    ) -> Effect {
        let (at, end) = if kind == Extent::Linewise {
            (self.line_start(from), self.line_end(to))
        } else if from == to && from == self.line_start(from) {
            (from, self.end_of_nothing(from))
        } else {
            (from, to)
        };
        let cased: String = self.buffer_state.text[at..end]
            .chars()
            .map(|c| recase(op, c))
            .collect();
        let effect = self.recased_to(at, end - at, cased);
        self.buffer_state.marks.in_place = true;
        self.window.cursor = from;
        self.clamp();
        effect
    }

    /// `cased` over the `len` bytes at `at`. Letters that had that case
    /// are no change, but `[` and `]` go around them all the same.
    pub(super) fn recased_to(
        &mut self,
        at: usize,
        len: usize,
        cased: String,
    ) -> Effect {
        if self.buffer_state.text[at..at + len] != cased {
            return self.replace(at, len, cased);
        }
        let close = self.last_char_before(at + len, at);
        let marks = [('[', self.pos_at(at)), (']', self.pos_at(close))];
        self.buffer_state.marks.local.extend(marks);
        self.nothing_changed()
    }
}

/// One char as `op` leaves it.
pub fn recase(op: Operator, c: char) -> char {
    if op == Operator::Rot13 {
        return rot13(c);
    }
    let upper = match op {
        Operator::Upper => true,
        Operator::Lower => false,
        _ => c.is_lowercase(),
    };
    let cased: alloc::vec::Vec<char> = if upper {
        c.to_uppercase().collect()
    } else {
        c.to_lowercase().collect()
    };
    match cased[..] {
        [one] => one,
        _ => c,
    }
}

/// `c` moved 13 places in the alphabet; twice is where it began.
fn rot13(c: char) -> char {
    let by = match c.to_ascii_lowercase() {
        'a'..='m' => 13,
        'n'..='z' => -13,
        _ => 0,
    };
    u32::from(c).checked_add_signed(by).and_then(char::from_u32).unwrap_or(c)
}
