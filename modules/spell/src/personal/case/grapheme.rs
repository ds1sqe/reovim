//! Modified Rust translation of utf8proc v2.12.0 grapheme state and
//! Neovim v0.12.6 cluster advancement. See Spell's NOTICE and licenses.

use super::properties;

const START: u8 = 0;
const OTHER: u8 = 1;
const CR: u8 = 2;
const LF: u8 = 3;
const CONTROL: u8 = 4;
const EXTEND: u8 = 5;
const L: u8 = 6;
const V: u8 = 7;
const T: u8 = 8;
const LV: u8 = 9;
const LVT: u8 = 10;
const RI: u8 = 11;
const SPACING_MARK: u8 = 12;
const PREPEND: u8 = 13;
const ZWJ: u8 = 14;
const PICTOGRAPHIC: u8 = 19;
const PICTOGRAPHIC_ZWJ: u8 = 20;

const INDIC_LINKER: u8 = 1;
const INDIC_CONSONANT: u8 = 2;
const INDIC_EXTEND: u8 = 3;

/// Raw utf8proc state, without Neovim's cluster adjustments.
#[derive(Default)]
pub(super) struct Break {
    boundary: u8,
    indic: u8,
}

impl Break {
    /// Whether the raw grapheme rules permit a boundary between two scalars.
    pub(super) fn between(&mut self, left: char, right: char) -> bool {
        let (left_boundary, left_indic) = properties(left);
        let (right_boundary, right_indic) = properties(right);
        if self.boundary == START {
            // utf8proc 2.12 starts GB9c from the left property's Indic state.
            self.boundary = left_boundary;
            self.indic = left_indic;
        }
        let separated = simple(self.boundary, right_boundary)
            && !(self.indic == INDIC_LINKER && right_indic == INDIC_CONSONANT);
        if self.indic != INDIC_LINKER || right_indic != INDIC_EXTEND {
            self.indic = right_indic;
        }
        self.boundary = next_boundary(self.boundary, right_boundary);
        separated
    }
}

const fn simple(left: u8, right: u8) -> bool {
    match (left, right) {
        (CR, LF) => false,
        (START | CR..=CONTROL, _) | (_, CR..=CONTROL) => true,
        (L, L | V | LV | LVT)
        | (LV | V, V | T)
        | (LVT | T, T)
        | (_, EXTEND | ZWJ | SPACING_MARK)
        | (PREPEND, _)
        | (PICTOGRAPHIC_ZWJ, PICTOGRAPHIC)
        | (RI, RI) => false,
        _ => true,
    }
}

const fn next_boundary(left: u8, right: u8) -> u8 {
    match (left, right) {
        (RI, RI) => OTHER,
        (PICTOGRAPHIC, EXTEND) => PICTOGRAPHIC,
        (PICTOGRAPHIC, ZWJ) => PICTOGRAPHIC_ZWJ,
        _ => right,
    }
}

/// Iterate cluster starts under the fixed Neovim ASCII/Arabic profile.
pub(super) fn clusters(word: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut offset = 0;
    core::iter::from_fn(move || {
        let rest = &word[offset..];
        let first = rest.chars().next()?;
        let start = offset;
        offset += cluster_len(rest);
        Some((start, first))
    })
}

fn cluster_len(word: &str) -> usize {
    let mut chars = word.char_indices();
    let Some((_, mut previous)) = chars.next() else {
        return 0;
    };
    let mut state = Break::default();
    for (offset, ch) in chars {
        if ch.is_ascii()
            || (state.between(previous, ch) && !arabic(previous, ch))
        {
            return offset;
        }
        previous = ch;
    }
    word.len()
}

const fn arabic(left: char, right: char) -> bool {
    left == '\u{644}'
        && matches!(right, '\u{622}' | '\u{623}' | '\u{625}' | '\u{627}')
}
