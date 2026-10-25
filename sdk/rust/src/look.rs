//! A look: what a run of text is drawn in, bits and never a theme's
//! name for one. `crate::sgr` resolves a meaning to a look; this
//! module knows no meaning at all, only what a terminal draws.
//!
//! One `u64`. Bits 0-11 are the attrs, one bit apiece, the rest 0.
//! Bits 12-37 are the foreground: the low 24 its value, the top 2 its
//! kind — 0 unset, 1 a palette index 0-255, 2 an
//! rgb triple packed `r<<16 | g<<8 | b`, 3 explicit terminal default
//! (value zero). Bits 38-63 are the
//! background, the same shape, 26 higher. 0 is no look at all, and no
//! run ever holds it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Bold.
pub const BOLD: u64 = 1;
/// Dim.
pub const DIM: u64 = 2;
/// Italic.
pub const ITALIC: u64 = 4;
/// Underline.
pub const UNDERLINE: u64 = 8;
/// Inverse (reverse video).
pub const INVERSE: u64 = 16;
/// Strike-through.
pub const STRIKE: u64 = 32;
/// Not drawn: the cell is left out and the row closes up over it.
///
/// It draws in no SGR parameter, so [`params`] writes nothing for it
/// and a drawer takes the cell out instead. Every hidden cell of the
/// row the cursor is on is drawn after all, as nvim's `concealcursor`
/// default leaves that one line alone.
pub const HIDDEN: u64 = 64;

/// Every attr and the SGR parameter it draws in, in the order
/// [`params`] writes them.
const ATTRS: [(u64, &str); 6] = [
    (BOLD, "1"),
    (DIM, "2"),
    (ITALIC, "3"),
    (UNDERLINE, "4"),
    (INVERSE, "7"),
    (STRIKE, "9"),
];

/// Where the foreground's 26 bits start; the background's are the
/// same shape this many bits higher.
const FG: u32 = 12;
const BG: u32 = 38;
/// The 26 bits one color takes: the low 24 its value, the top 2 its
/// kind.
const COLOR: u64 = (1 << 26) - 1;
const VALUE: u64 = (1 << 24) - 1;

const PALETTE: u64 = 1;
const RGB: u64 = 2;

/// Explicit terminal default, distinct from an unset colour field.
///
/// ```
/// use reovim_sdk::look;
/// assert_eq!(look::params(look::fg(look::DEFAULT)), "39");
/// ```
pub const DEFAULT: u32 = 3 << 24;

/// A palette color 0-255, packed for [`fg`] or [`bg`].
#[must_use]
pub fn palette(n: u8) -> u32 {
    (1 << 24) | u32::from(n)
}

/// An rgb color, packed for [`fg`] or [`bg`].
#[must_use]
pub fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (2 << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// `color` (from [`palette`], [`rgb`] or [`DEFAULT`]) as a foreground.
#[must_use]
pub fn fg(color: u32) -> u64 {
    (u64::from(color) & COLOR) << FG
}

/// `color` as a look's background.
#[must_use]
pub fn bg(color: u32) -> u64 {
    (u64::from(color) & COLOR) << BG
}

/// Whether a packed look contains only supported attributes and colours.
///
/// ```
/// use reovim_sdk::look;
/// assert!(look::valid(look::BOLD | look::fg(look::DEFAULT)));
/// assert!(!look::valid(1 << 11));
/// ```
#[must_use]
pub fn valid(style: u64) -> bool {
    let attrs = BOLD | DIM | ITALIC | UNDERLINE | INVERSE | STRIKE | HIDDEN;
    if style & ((1 << FG) - 1) & !attrs != 0 {
        return false;
    }
    [FG, BG].into_iter().all(|shift| {
        let color = style >> shift & COLOR;
        let value = color & VALUE;
        match color >> 24 {
            0 | 3 => value == 0,
            PALETTE => value <= 255,
            RGB => true,
            _ => false,
        }
    })
}

/// Layer `top` over `base`, retaining fields that `top` does not set.
///
/// Foreground and background replace their respective fields; attributes
/// accumulate because a look has no attribute-clear representation.
///
/// ```
/// use reovim_sdk::look::{self, BOLD, ITALIC, bg, fg, palette};
/// let ink = ITALIC | fg(palette(2));
/// let paper = BOLD | bg(palette(236));
/// assert_eq!(look::over(ink, paper), ink | paper);
/// assert_eq!(look::over(ink, fg(palette(4))), ITALIC | fg(palette(4)));
/// ```
#[must_use]
pub fn over(base: u64, top: u64) -> u64 {
    let mut combined = base | top;
    for shift in [FG, BG] {
        let mask = COLOR << shift;
        if top & mask != 0 {
            combined = (combined & !mask) | (top & mask);
        }
    }
    combined
}

/// One color of `look`, at bit `shift`, as the SGR parameter a
/// terminal draws it in: `base` a palette 0-7 takes, `base + 60` a
/// palette 8-15, and `wide` the escape a palette past 15 or an rgb
/// one takes. Unset draws nothing; explicit default draws 39 or 49.
fn part(look: u64, shift: u32, base: u64, wide: u64) -> Option<String> {
    let packed = (look >> shift) & COLOR;
    let value = packed & VALUE;
    match packed >> 24 {
        PALETTE if value < 8 => Some(format!("{}", base + value)),
        PALETTE if value < 16 => Some(format!("{}", base + 60 + (value - 8))),
        PALETTE => Some(format!("{wide};5;{value}")),
        3 if value == 0 => Some(format!("{}", base + 9)),
        RGB => {
            let r = value >> 16 & 0xFF;
            let g = value >> 8 & 0xFF;
            let b = value & 0xFF;
            Some(format!("{wide};2;{r};{g};{b}"))
        }
        _ => None,
    }
}

/// The SGR parameters `look` draws in, joined by `;`: the attrs it
/// holds first, then its foreground, then its background. A run never
/// holds a look of 0, so this is never asked to draw nothing.
#[must_use]
pub fn params(look: u64) -> String {
    let mut parts: Vec<String> = Vec::new();
    for &(bit, code) in &ATTRS {
        if look & bit != 0 {
            parts.push(String::from(code));
        }
    }
    parts.extend(part(look, FG, 30, 38));
    parts.extend(part(look, BG, 40, 48));
    parts.join(";")
}

/// `text` with every run of `runs` (`from`, `to`, look) drawn in its
/// own [`params`], reset after it.
///
/// `to` past `text`'s own length draws the one byte past it as a
/// space, which is how a run that takes a line's newline shows.
/// `runs` should be in order of `from` and not overlap, for what they
/// draw to mean anything, but this never panics on one that does not:
/// a run before the last one drawn, one whose `to` comes before its
/// own `from`, or one that does not cut `text` on a char's own
/// boundary, is skipped whole and paints nothing — the frame these
/// runs come in may be another Client's, corrupted or merely stale.
#[must_use]
pub fn painted(text: &str, runs: &[(u64, u64, u64)]) -> String {
    let len = text.len();
    let mut out = String::new();
    let mut at = 0;
    for &(from, to, look) in runs {
        let from = usize::try_from(from).unwrap_or(len).min(len);
        let raw_to = usize::try_from(to).unwrap_or(len);
        let end = raw_to.min(len);
        let boundary =
            text.is_char_boundary(from) && text.is_char_boundary(end);
        if from < at || end < from || !boundary {
            continue;
        }
        let pad = if raw_to > len { " " } else { "" };
        let _ = write!(
            out,
            "{}\x1b[{}m{}{pad}\x1b[0m",
            &text[at..from],
            params(look),
            &text[from..end],
        );
        at = end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::{
        BOLD, DIM, INVERSE, ITALIC, STRIKE, UNDERLINE, bg, fg, over, painted,
        palette, params, rgb,
    };

    #[test]
    fn layers_keep_unset_fields_and_override_explicit_colours() {
        let base = ITALIC | fg(rgb(12, 34, 56)) | bg(palette(3));
        assert_eq!(over(base, 0), base);
        assert_eq!(over(0, base), base);
        assert_eq!(over(base, BOLD), base | BOLD);
        assert_eq!(
            over(base, fg(palette(0))),
            ITALIC | fg(palette(0)) | bg(palette(3))
        );
        assert_eq!(
            over(base, UNDERLINE | bg(rgb(200, 100, 50))),
            ITALIC | UNDERLINE | fg(rgb(12, 34, 56)) | bg(rgb(200, 100, 50))
        );
    }

    #[test]
    fn explicit_default_replaces_colour_and_keeps_other_fields() {
        let base = ITALIC | fg(rgb(12, 34, 56)) | bg(palette(3));
        let reset = fg(super::DEFAULT);
        assert_eq!(over(base, reset), ITALIC | reset | bg(palette(3)));
        assert_eq!(params(over(base, reset)), "3;39;43");
        assert_eq!(params(bg(super::DEFAULT)), "49");
        assert_eq!(over(base, 0), base);
        assert!(!super::valid(fg(super::DEFAULT | 1)));
        assert!(!super::valid(fg((1 << 24) | 256)));
    }

    #[test]
    fn each_attr_prints_its_own_sgr_number() {
        let attrs = [
            (BOLD, "1"),
            (DIM, "2"),
            (ITALIC, "3"),
            (UNDERLINE, "4"),
            (INVERSE, "7"),
            (STRIKE, "9"),
        ];
        for (attr, code) in attrs {
            assert_eq!(params(attr), code);
        }
    }

    #[test]
    fn bold_and_inverse_print_both_in_that_order() {
        assert_eq!(params(BOLD | INVERSE), "1;7");
    }

    #[test]
    fn a_palette_color_under_eight_is_thirty_or_forty_plus_it() {
        assert_eq!(params(fg(palette(4))), "34");
        assert_eq!(params(bg(palette(4))), "44");
    }

    #[test]
    fn a_palette_color_eight_to_fifteen_is_the_bright_one() {
        assert_eq!(params(fg(palette(12))), "94");
        assert_eq!(params(bg(palette(12))), "104");
    }

    #[test]
    fn a_palette_color_past_fifteen_is_the_wide_escape() {
        assert_eq!(params(fg(palette(208))), "38;5;208");
        assert_eq!(params(bg(palette(208))), "48;5;208");
    }

    #[test]
    fn an_rgb_color_is_the_wide_escape_of_two() {
        assert_eq!(params(fg(rgb(10, 20, 30))), "38;2;10;20;30");
        assert_eq!(params(bg(rgb(1, 2, 3))), "48;2;1;2;3");
    }

    #[test]
    fn painted_wraps_each_run_and_resets_after_it() {
        let runs = [(0, 3, fg(palette(4)))];
        assert_eq!(painted("bin", &runs), "\x1b[34mbin\x1b[0m");
    }

    #[test]
    fn a_run_past_the_text_paints_one_space_past_it() {
        let runs = [(0, 4, INVERSE)];
        assert_eq!(painted("abc", &runs), "\x1b[7mabc \x1b[0m");
    }

    /// A run whose `to` comes before its own `from` is a Client's
    /// mistake, or worse, and not a range to slice on.
    #[test]
    fn a_run_that_goes_backwards_is_skipped_whole() {
        let runs = [(5, 2, INVERSE)];
        assert_eq!(painted("plain text", &runs), "plain text");
    }

    /// A run whose `to` lands inside a multi-byte char (`한` is bytes
    /// 1..4 of "a한b") is skipped whole, not sliced at the byte it
    /// named.
    #[test]
    fn a_run_ending_inside_a_char_is_skipped_whole() {
        let runs = [(0, 2, INVERSE)];
        assert_eq!(painted("a한b", &runs), "a한b");
    }

    /// A run whose `from` lands inside a multi-byte char, likewise.
    #[test]
    fn a_run_starting_inside_a_char_is_skipped_whole() {
        let runs = [(2, 4, INVERSE)];
        assert_eq!(painted("a한b", &runs), "a한b");
    }
}
