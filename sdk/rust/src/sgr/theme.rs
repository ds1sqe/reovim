//! One Client's validated overrides over the SDK default palette.

use alloc::collections::BTreeMap;
use alloc::string::String;
use reovim_kernel_interface::Error;

use crate::look;

/// A palette owned by one Client, with no process-global state.
///
/// ```
/// use reovim_sdk::{look, sgr};
/// let theme = sgr::Theme::new(&[("number", look::BOLD)], &[]).unwrap();
/// assert_eq!(theme.look(sgr::NUMBER), look::BOLD);
/// ```
#[derive(Clone, Debug, Default)]
pub struct Theme {
    meanings: BTreeMap<u64, u64>,
    captures: BTreeMap<String, u64>,
}

impl Theme {
    /// Validate a complete replacement over the SDK defaults.
    ///
    /// Duplicates, unknown meanings, malformed looks and conceal changes
    /// return `Invalid`; the caller keeps its preceding palette.
    ///
    /// # Errors
    /// Returns `Invalid` for an unknown meaning, duplicate or invalid look.
    ///
    /// ```
    /// use reovim_sdk::{look, sgr};
    /// assert!(sgr::Theme::new(&[("unknown", look::BOLD)], &[]).is_err());
    /// ```
    pub fn new(
        meanings: &[(&str, u64)],
        captures: &[(&str, u64)],
    ) -> Result<Self, Error> {
        let mut theme = Self::default();
        for &entry in meanings {
            insert_meaning(&mut theme.meanings, entry)?;
        }
        for &entry in captures {
            insert_capture(&mut theme.captures, entry)?;
        }
        Ok(theme)
    }

    /// Resolve a semantic meaning, falling back to the SDK default.
    ///
    /// ```
    /// use reovim_sdk::sgr;
    /// assert_eq!(sgr::Theme::default().look(sgr::BLUE), sgr::look(sgr::BLUE));
    /// ```
    #[must_use]
    pub fn look(&self, meaning: u64) -> u64 {
        self.meanings
            .get(&super::base(meaning))
            .copied()
            .unwrap_or_else(|| super::look(meaning))
    }

    /// Resolve a capture through dotted parents and SDK defaults.
    ///
    /// ```
    /// use reovim_sdk::{look, sgr};
    /// let theme = sgr::Theme::new(&[], &[("string", look::BOLD)]).unwrap();
    /// assert_eq!(theme.capture("string.custom"), look::BOLD);
    /// assert_eq!(theme.capture("unrecognized"), 0);
    /// ```
    #[must_use]
    pub fn capture(&self, name: &str) -> u64 {
        core::iter::successors(Some(name), |held| {
            held.rsplit_once('.').map(|(parent, _)| parent)
        })
        .find_map(|name| {
            self.captures
                .get(name)
                .copied()
                .or_else(|| super::capture_group(name))
        })
        .unwrap_or(0)
    }
}

fn insert_meaning(
    meanings: &mut BTreeMap<u64, u64>,
    (name, style): (&str, u64),
) -> Result<(), Error> {
    let id = meaning(name).ok_or(Error::Invalid)?;
    if !look::valid(style)
        || (style & look::HIDDEN != 0) != (id == super::MARKER)
        || meanings.insert(id, style).is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn insert_capture(
    captures: &mut BTreeMap<String, u64>,
    (name, style): (&str, u64),
) -> Result<(), Error> {
    if !valid_capture(name)
        || matches!(name, "none" | "spell" | "nospell" | "conceal")
            && style != 0
        || !look::valid(style)
        || style & look::HIDDEN != 0
        || captures.insert(name.into(), style).is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn valid_capture(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name
            .chars()
            .any(|c| c == '@' || c.is_control() || c.is_whitespace())
        && name.split('.').all(|part| !part.is_empty())
}

fn meaning(name: &str) -> Option<u64> {
    Some(match name {
        "selection" => super::SELECTION,
        "match" => super::MATCH,
        "incsearch" => super::INCSEARCH,
        "folded" => super::FOLDED,
        "foldcolumn" => super::FOLD_COLUMN,
        "rainbow1" => super::RAINBOW1,
        "rainbow2" => super::RAINBOW2,
        "rainbow3" => super::RAINBOW3,
        "rainbow4" => super::RAINBOW4,
        "rainbow5" => super::RAINBOW5,
        "rainbow6" => super::RAINBOW6,
        "blue" => super::BLUE,
        "green" => super::GREEN,
        "red" => super::RED,
        "red_bold" => super::RED_BOLD,
        "bold" => super::BOLD,
        "yellow" => super::YELLOW,
        "dim" => super::DIM,
        "heading" => super::HEADING,
        "emphasis" => super::EMPHASIS,
        "strong" => super::STRONG,
        "code" => super::CODE,
        "quote" => super::QUOTE,
        "rule" => super::RULE,
        "link" => super::LINK,
        "fence" => super::FENCE,
        "marker" => super::MARKER,
        "whitespace" => super::WHITESPACE,
        "number" => super::NUMBER,
        "number.current" => super::NUMBER_CURRENT,
        "cursorline" => super::CURSORLINE,
        "colorcolumn" => super::COLORCOLUMN,
        "picker.selection" => super::PICKER_SELECTION,
        "diagnostic.error" => super::DIAGNOSTIC_ERROR,
        "diagnostic.warning" => super::DIAGNOSTIC_WARNING,
        "diagnostic.information" => super::DIAGNOSTIC_INFORMATION,
        "diagnostic.hint" => super::DIAGNOSTIC_HINT,
        "normal" => super::NORMAL,
        "statusline" => super::STATUSLINE,
        "bufferline" => super::BUFFERLINE,
        "bufferline.current" => super::BUFFERLINE_CURRENT,
        "minibuffer" => super::MINIBUFFER,
        "notification" => super::NOTIFICATION,
        "picker" => super::PICKER,
        "panel.background" => super::PANEL_BACKGROUND,
        "panel.title" => super::PANEL_TITLE,
        "whichkey" => super::WHICHKEY,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::Theme;
    use crate::{look, sgr};
    use alloc::vec;

    #[test]
    fn independent_palettes_replace_defaults_and_keep_fallbacks() {
        let ink = look::fg(look::DEFAULT);
        let theme = Theme::new(
            &[("number", ink)],
            &[("variable", ink), ("custom-name.한글", look::BOLD)],
        )
        .unwrap();
        assert_eq!(theme.look(sgr::NUMBER), ink);
        assert_eq!(theme.capture("variable.custom"), ink);
        assert_eq!(theme.capture("unknown"), 0);
        assert_eq!(theme.capture("custom-name.한글.nested"), look::BOLD);
        assert_eq!(Theme::default().look(sgr::NUMBER), sgr::look(sgr::NUMBER));
        assert_eq!(theme.look(sgr::MARKER), look::HIDDEN);
        assert_eq!(
            theme.look(sgr::PICKER_SELECTION),
            sgr::look(sgr::PICKER_SELECTION)
        );
    }

    #[test]
    fn diagnostic_defaults_leave_text_ink_and_accept_named_overrides() {
        for (name, id) in [
            ("diagnostic.error", sgr::DIAGNOSTIC_ERROR),
            ("diagnostic.warning", sgr::DIAGNOSTIC_WARNING),
            ("diagnostic.information", sgr::DIAGNOSTIC_INFORMATION),
            ("diagnostic.hint", sgr::DIAGNOSTIC_HINT),
        ] {
            assert_eq!(Theme::default().look(id), look::UNDERLINE);
            let theme = Theme::new(&[(name, look::ITALIC)], &[]).unwrap();
            assert_eq!(theme.look(id), look::ITALIC);
            let ink = look::fg(look::rgb(12, 34, 56));
            assert_eq!(look::over(ink, sgr::look(id)), ink | look::UNDERLINE);
        }
    }

    #[test]
    fn invalid_data_never_yields_a_replacement() {
        for entries in [
            vec![("unknown", 0)],
            vec![("number", 0), ("number", look::BOLD)],
            vec![("number", look::HIDDEN)],
            vec![("marker", 0)],
            vec![("number", 1 << 11)],
        ] {
            assert!(Theme::new(&entries, &[]).is_err());
        }
        for entries in [
            vec![("@keyword", 0)],
            vec![("keyword..function", 0)],
            vec![("keyword", look::HIDDEN)],
            vec![("keyword", 0), ("keyword", look::BOLD)],
        ] {
            assert!(Theme::new(&[], &entries).is_err());
        }
    }
}

#[test]
fn rainbow_slots_are_semantic_theme_data_with_closed_names() {
    use crate::{look, sgr};
    let entries = [
        ("rainbow1", sgr::RAINBOW1, look::rgb(122, 162, 247)),
        ("rainbow2", sgr::RAINBOW2, look::rgb(187, 154, 247)),
        ("rainbow3", sgr::RAINBOW3, look::rgb(125, 207, 255)),
        ("rainbow4", sgr::RAINBOW4, look::rgb(158, 206, 106)),
        ("rainbow5", sgr::RAINBOW5, look::rgb(255, 158, 100)),
        ("rainbow6", sgr::RAINBOW6, look::rgb(224, 175, 104)),
    ];
    for (name, meaning, color) in entries {
        assert_eq!(sgr::Theme::default().look(meaning), look::fg(color));
        let custom = sgr::Theme::new(&[(name, look::ITALIC)], &[]).unwrap();
        assert_eq!(custom.look(meaning), look::ITALIC);
        assert_eq!(sgr::Theme::default().look(meaning), look::fg(color));
    }
    for unknown in ["rainbow0", "rainbow7", "rainbow01"] {
        assert_eq!(
            sgr::Theme::new(&[(unknown, 0)], &[]).unwrap_err(),
            reovim_kernel_interface::Error::Invalid
        );
    }
}
