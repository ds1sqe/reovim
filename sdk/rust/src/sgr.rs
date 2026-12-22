//! Semantic meanings and their default or per-Client [`Theme`] resolution.
//!
//! `SELECTION` and `MATCH` belong to Plugins. The next seven meanings
//! preserve the ANSI colours a Driver under `/bin` may print. Later
//! meanings describe Buffer decorations and Client regions.
//!
//! [`paint`] wraps text in a meaning's escape and [`style`] decodes it.
//! [`look()`] resolves the default theme; [`Theme`] resolves validated
//! overrides without changing Driver ANSI meanings.
//!
//! [`csi`] and [`plain`] remove escapes without interpreting meanings.

mod default;
mod theme;

pub use theme::Theme;

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::look::{self, palette};

/// A Plugin's selection over whole characters. For a partial tab use
/// [`clipped_selection`]. Both resolve to the same look.
///
/// ```
/// use reovim_sdk::sgr;
/// assert_eq!(sgr::selection_edges(sgr::SELECTION), Some((0, 0)));
/// ```
pub const SELECTION: u64 = 1;

// Bit 11 is reserved in looks and outside the range of meaning IDs.
// Only the first and last character can be clipped. General per-cell
// spans would need new window::Span fields and a new API version for
// every Plugin that paints them.
const CLIPPED: u64 = 1 << 11;

/// Select a byte span, leaving this many cells plain at its first and
/// last tab edges. A stop of 256 leaves at most 255 cells on a side.
///
/// ```
/// use reovim_sdk::sgr;
/// assert_eq!(sgr::clipped_selection(0, 0), sgr::SELECTION);
/// ```
#[must_use]
pub const fn clipped_selection(left: u8, right: u8) -> u64 {
    if left == 0 && right == 0 {
        return SELECTION;
    }
    CLIPPED | ((left as u64) << 16) | ((right as u64) << 24)
}

/// The cells to leave plain at a selection's left and right edges.
///
/// ```
/// use reovim_sdk::sgr::{clipped_selection, selection_edges};
/// assert_eq!(selection_edges(clipped_selection(1, 4)), Some((1, 4)));
/// ```
#[must_use]
pub const fn selection_edges(meaning: u64) -> Option<(u8, u8)> {
    let [_, _, left, right, ..] = meaning.to_le_bytes();
    if clipped_selection(left, right) == meaning {
        Some((left, right))
    } else {
        None
    }
}

/// A span that matches the last search: the Plugin's own.
pub const MATCH: u64 = 2;
/// Bold blue, the first of the seven a Driver under `/bin` may print
/// in: what one of these means is the color alone, and which stands
/// for what is the caller's.
pub const BLUE: u64 = 3;
/// Green.
pub const GREEN: u64 = 4;
/// Red.
pub const RED: u64 = 5;
/// Bold red.
pub const RED_BOLD: u64 = 6;
/// Bold.
pub const BOLD: u64 = 7;
/// Yellow.
pub const YELLOW: u64 = 8;
/// Dim.
pub const DIM: u64 = 9;

/// A heading, the first of the nine a decoration means: a Plugin over
/// a Buffer serves the construct and the theme says the look.
pub const HEADING: u64 = 10;
/// Emphasised text.
pub const EMPHASIS: u64 = 11;
/// Strongly emphasised text.
pub const STRONG: u64 = 12;
/// A code span.
pub const CODE: u64 = 13;
/// A quoted block.
pub const QUOTE: u64 = 14;
/// A horizontal rule.
pub const RULE: u64 = 15;
/// A link.
pub const LINK: u64 = 16;
/// A fenced block, tinted for its whole width.
pub const FENCE: u64 = 17;
/// The marker of a construct, which the drawer conceals: the one row
/// of the theme whose look carries [`crate::look::HIDDEN`].
pub const MARKER: u64 = 18;

/// A whitespace cell; runtime theme providers resolve these UI meanings.
pub const WHITESPACE: u64 = 19;
/// A line number.
pub const NUMBER: u64 = 20;
/// The cursor line's number.
pub const NUMBER_CURRENT: u64 = 21;
/// The cursor line's background.
pub const CURSORLINE: u64 = 22;
/// A configured color column.
pub const COLORCOLUMN: u64 = 23;
/// The selected picker entry.
pub const PICKER_SELECTION: u64 = 24;
/// An error diagnostic, underlined in the default theme.
pub const DIAGNOSTIC_ERROR: u64 = 25;
/// A warning diagnostic, underlined in the default theme.
pub const DIAGNOSTIC_WARNING: u64 = 26;
/// An information diagnostic, underlined in the default theme.
pub const DIAGNOSTIC_INFORMATION: u64 = 27;
/// A hint diagnostic, underlined in the default theme.
pub const DIAGNOSTIC_HINT: u64 = 28;

/// The editing surface's default foreground and background.
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::NORMAL);
/// ```
pub const NORMAL: u64 = 29;
/// The active status row (nvim `StatusLine`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::STATUSLINE);
/// ```
pub const STATUSLINE: u64 = 30;
/// The buffer tab row (nvim `TabLine`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::BUFFERLINE);
/// ```
pub const BUFFERLINE: u64 = 31;
/// The current buffer tab (nvim `TabLineSel`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::BUFFERLINE_CURRENT);
/// ```
pub const BUFFERLINE_CURRENT: u64 = 32;
/// The command row (nvim `MsgArea`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::MINIBUFFER);
/// ```
pub const MINIBUFFER: u64 = 33;
/// A notification surface (nvim `NormalFloat`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::NOTIFICATION);
/// ```
pub const NOTIFICATION: u64 = 34;
/// The picker surface (nvim `Pmenu`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::PICKER);
/// ```
pub const PICKER: u64 = 35;
/// The key-hint surface (nvim `NormalFloat`).
///
/// ```
/// use reovim_sdk::sgr;
/// let _style = sgr::look(sgr::WHICHKEY);
/// ```
pub const WHICHKEY: u64 = 36;
/// A transient operation highlight (nvim `IncSearch`).
///
/// ```
/// let _style = reovim_sdk::sgr::look(reovim_sdk::sgr::INCSEARCH);
/// ```
pub const INCSEARCH: u64 = 37;
/// A closed fold summary (nvim `Folded`).
///
/// ```
/// let _style = reovim_sdk::sgr::look(reovim_sdk::sgr::FOLDED);
/// ```
pub const FOLDED: u64 = 38;

/// The fold-column gutter (nvim `FoldColumn`).
///
/// ```
/// assert!(reovim_sdk::sgr::FOLD_COLUMN > 0);
/// ```
pub const FOLD_COLUMN: u64 = 39;

/// Nesting palette slot 1, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW1), 0);
/// ```
pub const RAINBOW1: u64 = 40;

/// Nesting palette slot 2, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW2), 0);
/// ```
pub const RAINBOW2: u64 = 41;

/// Nesting palette slot 3, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW3), 0);
/// ```
pub const RAINBOW3: u64 = 42;

/// Nesting palette slot 4, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW4), 0);
/// ```
pub const RAINBOW4: u64 = 43;

/// Nesting palette slot 5, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW5), 0);
/// ```
pub const RAINBOW5: u64 = 44;

/// Nesting palette slot 6, resolved by the Client theme.
///
/// ```
/// assert_ne!(reovim_sdk::sgr::look(reovim_sdk::sgr::RAINBOW6), 0);
/// ```
pub const RAINBOW6: u64 = 45;

/// Text and background of placed tool windows.
///
/// ```
/// use reovim_sdk::{look, sgr};
/// let panel = sgr::look(sgr::PANEL_BACKGROUND);
/// assert_eq!(panel & look::bg(u32::MAX), look::bg(look::rgb(16, 17, 22)));
/// ```
pub const PANEL_BACKGROUND: u64 = 46;
/// Title text layered over a tool panel.
///
/// ```
/// use reovim_sdk::{look, sgr};
/// assert_eq!(sgr::look(sgr::PANEL_TITLE), look::BOLD);
/// ```
pub const PANEL_TITLE: u64 = 47;

/// The seven a Driver may write, in [`style`]'s search order.
const DRIVEN: [u64; 7] = [BLUE, GREEN, RED, RED_BOLD, BOLD, YELLOW, DIM];

/// Every meaning and the look this theme resolves it to. `params` of
/// each of the seven a Driver writes is the string this crate always
/// drew it in, so the bytes of `ls`, `dmesg` and `watch` do not move
/// with it.
fn driven() -> [(u64, u64); 7] {
    [
        (BLUE, look::BOLD | look::fg(palette(4))),
        (GREEN, look::fg(palette(2))),
        (RED, look::fg(palette(1))),
        (RED_BOLD, look::BOLD | look::fg(palette(1))),
        (BOLD, look::BOLD),
        (YELLOW, look::fg(palette(3))),
        (DIM, look::DIM),
    ]
}

const fn base(meaning: u64) -> u64 {
    if selection_edges(meaning).is_some() { SELECTION } else { meaning }
}

/// The look this theme resolves `meaning` to; 0 for one it holds not,
/// which is no look and no run holds it.
#[must_use]
pub fn look(meaning: u64) -> u64 {
    let meaning = base(meaning);
    default::meaning(meaning).unwrap_or_else(|| {
        driven().iter().find(|&&(m, _)| m == meaning).map_or(0, |&(_, l)| l)
    })
}

/// Resolve a tree-sitter capture name (without `@`) in the default theme.
/// Unknown dotted subgroups fall back to their parent, as in Neovim.
/// Unknown roots and non-colour metadata resolve to zero.
///
/// ```
/// use reovim_sdk::sgr;
/// assert_eq!(sgr::capture("keyword.unknown"), sgr::capture("keyword"));
/// assert_ne!(sgr::capture("keyword"), sgr::capture("string"));
/// assert_eq!(sgr::capture("spell"), 0);
/// ```
#[must_use]
pub fn capture(mut name: &str) -> u64 {
    loop {
        if let Some(look) = capture_group(name) {
            return look;
        }
        let Some((parent, _)) = name.rsplit_once('.') else { return 0 };
        name = parent;
    }
}

fn capture_group(name: &str) -> Option<u64> {
    default::capture(name)
}

/// The meaning an SGR parameter stands for, `None` for one none of
/// the seven a Driver may write draws in — the Plugin's own two
/// apart, which no Driver writes.
#[must_use]
pub fn style(code: &str) -> Option<u64> {
    DRIVEN.into_iter().find(|&meaning| look::params(look(meaning)) == code)
}

/// `text` in one SGR sequence when the run asked for color, reset
/// after it, so a line never leaks a color into the next.
#[must_use]
pub fn paint(color: bool, style: u64, text: &str) -> String {
    if !color {
        return text.to_string();
    }
    let resolved = look(style);
    if resolved == 0 {
        return text.to_string();
    }
    let len = u64::try_from(text.len()).unwrap_or(u64::MAX);
    look::painted(text, &[(0, len, resolved)])
}

/// What a control sequence begins with, and what a CSI's begins with.
const ESC: u8 = 0x1b;
const CSI: &str = "\x1b[";

/// The control sequence `seq` begins with: the parameters of an SGR,
/// `None` for a sequence that is not one, and what follows it either
/// way.
///
/// A CSI ends at its first byte of 0x40-0x7E, and an escape that
/// begins no CSI is one byte of nothing. `None` for a sequence that is
/// not whole yet, which is the caller's own carry.
#[must_use]
pub fn csi(seq: &str) -> Option<(Option<&str>, &str)> {
    let Some(body) = seq.strip_prefix(CSI) else {
        return (seq.len() > 1).then(|| (None, &seq[1..]));
    };
    let end = body.bytes().position(|b| (0x40..=0x7e).contains(&b))?;
    let code = (body.as_bytes()[end] == b'm').then(|| &body[..end]);
    Some((code, &body[end + 1..]))
}

/// A CSI's own bytes, `0x40-0x7E` apart, are always ASCII, so the
/// byte after `[` to the first of those is the same body [`csi`]
/// takes apart, worked over bytes that need not be UTF-8.
fn csi_body(after_bracket: &[u8]) -> Option<(Option<&[u8]>, &[u8])> {
    let end = after_bracket.iter().position(|&b| (0x40..=0x7e).contains(&b))?;
    let code = (after_bracket[end] == b'm').then(|| &after_bracket[..end]);
    Some((code, &after_bracket[end + 1..]))
}

/// `bytes` with every whole CSI sequence taken out: a reader with no
/// colour sees a Driver's own escapes stripped this way.
///
/// `cat` of anything under `/bin` is a bin too, so unlike [`csi`] —
/// which a chunked reader may carry a lone escape past, presuming a
/// Driver never writes one alone — this keeps an escape byte that
/// begins no CSI, and a CSI this one-shot answer cuts off in the
/// middle, as the content they may simply be.
#[must_use]
pub fn plain(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.iter().position(|&b| b == ESC) {
        out.extend_from_slice(&rest[..at]);
        rest = &rest[at..];
        let Some(body) = rest.strip_prefix(CSI.as_bytes()) else {
            out.push(ESC);
            rest = &rest[1..];
            continue;
        };
        let Some((_, after)) = csi_body(body) else {
            // Cut in the middle: nothing more of this one-shot answer
            // will complete it, so the escape and what follows stand.
            out.extend_from_slice(rest);
            rest = &[];
            break;
        };
        rest = after;
    }
    out.extend_from_slice(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{
        BLUE, BOLD, CODE, DIM, EMPHASIS, FENCE, GREEN, HEADING, LINK, MARKER,
        QUOTE, RED, RED_BOLD, RULE, STRONG, YELLOW, look, paint, plain, style,
    };
    use crate::look::{HIDDEN, params};

    /// Driver ANSI identities remain independent of mutable UI palettes.
    #[test]
    fn driver_meanings_keep_their_original_ansi_encoding() {
        let rows = [
            (BLUE, "1;34"),
            (GREEN, "32"),
            (RED, "31"),
            (RED_BOLD, "1;31"),
            (BOLD, "1"),
            (YELLOW, "33"),
            (DIM, "2"),
        ];
        for (meaning, code) in rows {
            assert_eq!(params(look(meaning)), code, "meaning {meaning}");
        }
    }

    /// The nine a decoration means: each has a look of its own, and
    /// `MARKER`'s is the one the drawer does not draw.
    #[test]
    fn every_decoration_means_a_look_and_marker_is_the_hidden_one() {
        let meanings =
            [HEADING, EMPHASIS, STRONG, CODE, QUOTE, RULE, LINK, FENCE, MARKER];
        for meaning in meanings {
            assert_ne!(look(meaning), 0, "meaning {meaning}");
        }
        assert_eq!(look(MARKER), HIDDEN);
    }

    #[test]
    fn a_meaning_no_row_holds_looks_like_nothing() {
        assert_eq!(look(0), 0);
    }

    #[test]
    fn style_finds_the_meaning_a_driver_s_own_code_stands_for() {
        assert_eq!(style("1;34"), Some(BLUE));
        assert_eq!(style("32"), Some(GREEN));
        assert_eq!(style("7"), None, "no Driver writes the Plugin's own");
    }

    #[test]
    fn paint_wraps_in_the_code_the_style_has_always_drawn_in() {
        assert_eq!(paint(true, BLUE, "bin"), "\x1b[1;34mbin\x1b[0m");
        assert_eq!(paint(false, BLUE, "bin"), "bin", "no color, no escape");
    }

    #[test]
    fn plain_takes_every_escape_out() {
        let said = b"\x1b[1;34mbin\x1b[0m  \x1b[32mls\x1b[0m  plain\n";
        assert_eq!(plain(said), b"bin  ls  plain\n");
    }

    #[test]
    fn plain_of_nothing_colored_is_the_same_bytes() {
        assert_eq!(plain(b"a  b  sub\n"), b"a  b  sub\n");
    }

    #[test]
    fn plain_keeps_an_escape_that_begins_no_csi() {
        // A small number's own bytes may hold 0x1b by coincidence; it
        // is not a Driver's escape, and no byte of it goes missing.
        let bytes = [1, 0x1b, 0, 0, 0, 0, 0, 0];
        assert_eq!(plain(&bytes), bytes);
    }

    #[test]
    fn plain_keeps_a_csi_this_one_shot_answer_cuts_off() {
        let bytes = b"one\x1b[3";
        assert_eq!(plain(bytes), bytes);
    }
}

#[test]
fn captures_keep_default_families_and_recursive_fallback() {
    assert_eq!(capture("keyword.function.language"), capture("keyword"));
    assert_eq!(capture("string.escape.language"), capture("string.escape"));
    assert_ne!(capture("string.escape"), capture("string"));
    assert_ne!(capture("keyword"), capture("string"));
    assert_ne!(capture("comment"), capture("string"));
    assert_eq!(capture("spell"), 0);
    assert_eq!(capture("nospell"), 0);
    assert_eq!(capture("conceal"), 0);
    assert_eq!(capture("unrecognized.nested"), 0);
}
