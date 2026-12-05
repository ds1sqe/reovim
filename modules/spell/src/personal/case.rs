//! Fixed-profile personal spelling capitalization and folded identity.
//!
//! Modified Rust translation of Neovim v0.12.6 spell.c/mbyte.c and
//! utf8proc v2.12.0. Copyright Neovim/Vim and utf8proc contributors.
//! See Spell's NOTICE and bundled upstream license texts.

use alloc::string::String;

mod data;
mod grapheme;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Caps {
    Lower,
    OneCap,
    AllCap,
    KeepCap,
}

/// Preserve source capitalization in native folded-record ordering.
pub(super) fn flags(word: &str) -> u8 {
    match capitals(word) {
        Caps::Lower => 0,
        Caps::OneCap => 0x02,
        Caps::AllCap => 0x04,
        Caps::KeepCap => 0x80,
    }
}

/// Return an eligible title spelling at the first spell-word cluster.
pub(super) fn title(word: &str) -> Option<String> {
    if capitals(word) != Caps::Lower {
        return None;
    }
    let (offset, first) = word_chars(word).next()?;
    let mut candidate = String::from(&word[..offset]);
    candidate.push(mapped(first, data::UPPER));
    candidate.push_str(&word[offset + first.len_utf8()..]);
    eligible(word, candidate)
}

/// Return an eligible spelling made with the pinned simple uppercase map.
pub(super) fn upper(word: &str) -> Option<String> {
    let candidate = word.chars().map(|ch| mapped(ch, data::UPPER)).collect();
    eligible(word, candidate)
}

fn eligible(word: &str, candidate: String) -> Option<String> {
    let accepted = candidate != word
        && permitted(capitals(word), capitals(&candidate))
        && spell_fold(word).eq(spell_fold(&candidate));
    accepted.then_some(candidate)
}

const fn permitted(source: Caps, candidate: Caps) -> bool {
    matches!(
        (source, candidate),
        (Caps::Lower, Caps::OneCap | Caps::AllCap)
            | (Caps::OneCap | Caps::KeepCap, Caps::AllCap)
    )
}

fn capitals(word: &str) -> Caps {
    let mut chars = word_chars(word);
    let Some((_, first)) = chars.next() else {
        return Caps::Lower;
    };
    let first_upper = is_upper(first);
    let mut all_upper = first_upper;
    let mut past_second = false;
    for (_, ch) in chars {
        let upper = is_upper(ch);
        if (past_second && all_upper && !upper) || (!all_upper && upper) {
            return Caps::KeepCap;
        }
        all_upper &= upper;
        past_second = true;
    }
    if all_upper {
        Caps::AllCap
    } else if first_upper {
        Caps::OneCap
    } else {
        Caps::Lower
    }
}

fn word_chars(word: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    grapheme::clusters(word).filter(|(_, ch)| is_word(*ch))
}

fn is_upper(ch: char) -> bool {
    mapped(ch, data::LOWER) != ch
}

fn is_word(ch: char) -> bool {
    let code = u32::from(ch);
    if code <= 0xff {
        return ch.is_ascii_alphanumeric()
            || matches!(code, 0xb5 | 0xc0..=0xd6 | 0xd8..=0xf6 | 0xf8..=0xff);
    }
    let index = data::NONWORD.partition_point(|(_, last)| *last < code);
    data::NONWORD.get(index).is_none_or(|(first, _)| *first > code)
}

fn mapped(ch: char, table: &[(u32, u32, i32)]) -> char {
    let code = u32::from(ch);
    let index = table.partition_point(|(_, last, _)| *last < code);
    let Some((_, _, delta)) =
        table.get(index).filter(|(first, _, _)| *first <= code)
    else {
        return ch;
    };
    code.checked_add_signed(*delta)
        .and_then(char::from_u32)
        .expect("pinned case map contains valid scalars")
}

fn properties(ch: char) -> (u8, u8) {
    let code = u32::from(ch);
    if (0xac00..=0xd7a3).contains(&code) {
        // The projection omits syllable rows covered by this exact rule.
        let boundary = if (code - 0xac00).is_multiple_of(28) { 9 } else { 10 };
        return (boundary, 0);
    }
    let index =
        data::PROPERTIES.partition_point(|(_, last, _, _)| *last < code);
    data::PROPERTIES
        .get(index)
        .filter(|(first, _, _, _)| *first <= code)
        .map_or((1, 0), |(_, _, boundary, indic)| (*boundary, *indic))
}

fn spell_fold(word: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = word.chars().peekable();
    core::iter::from_fn(move || {
        let ch = chars.next()?;
        Some(folded(ch, chars.peek().copied()))
    })
}

fn folded(ch: char, next: Option<char>) -> char {
    if matches!(ch, '\u{3a3}' | '\u{3c2}') {
        return if next.is_some_and(is_word) { '\u{3c3}' } else { '\u{3c2}' };
    }
    mapped(ch, data::FOLD)
}
