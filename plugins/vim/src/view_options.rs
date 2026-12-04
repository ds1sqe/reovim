//! Presentation values owned by set, shared through the typed snapshot.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{Blank, Listchars, Values};
use reovim_client_api::width;

use crate::Vim;

impl Vim {
    /// The coherent presentation values retained across Buffer stays.
    ///
    /// ```
    /// use reovim_plugin_vim::Vim;
    /// let mut vim = Vim::default();
    /// vim.set("wrap scrolloff=3");
    /// assert!(vim.view_options().wrap);
    /// assert_eq!(vim.view_options().scrolloff, 3);
    /// ```
    #[must_use]
    pub const fn view_options(&self) -> &Values {
        &self.window.view_options
    }

    pub(super) fn set_showbreak(&mut self, value: &str) -> bool {
        if !value.is_empty() && !reovim_client_api::single_cell(value) {
            return false;
        }
        self.window.view_options.continuation_mark = value.into();
        true
    }

    pub(super) fn set_foldmethod(&mut self, value: &str) -> bool {
        if !matches!(value, "marker" | "indent" | "syntax") {
            return false;
        }
        if self.window.view_options.foldmethod != value {
            self.window.view_options.foldmethod = value.into();
            self.fold_settings_changed(true);
        }
        true
    }

    pub(super) fn set_foldignore(&mut self, value: &str) -> bool {
        if value.len() > 256 || value.chars().any(char::is_control) {
            return false;
        }
        self.window.view_options.foldignore = value.into();
        self.refresh_indent_settings();
        true
    }

    fn refresh_indent_settings(&mut self) {
        if self.window.view_options.foldmethod == "indent" {
            self.fold_settings_changed(false);
        }
    }

    pub(super) fn set_tabstop(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u16>() else { return false };
        if !(1..=256).contains(&value) {
            return false;
        }
        self.window.view_options.tabstop = u64::from(value);
        self.window.want = self.wanted();
        self.window.row_top = None;
        self.reflowed();
        self.refresh_indent_settings();
        true
    }

    pub(super) fn set_shiftwidth(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u16>() else { return false };
        if value > 256 {
            return false;
        }
        self.window.view_options.shiftwidth = u64::from(value);
        self.refresh_indent_settings();
        true
    }

    pub(crate) fn tabstop(&self) -> usize {
        crate::counted(self.window.view_options.tabstop)
    }

    pub(crate) fn shiftwidth(&self) -> usize {
        let width = self.window.view_options.shiftwidth;
        if width == 0 { self.tabstop() } else { crate::counted(width) }
    }

    pub(super) fn set_foldlevel(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u32>() else { return false };
        self.fold_level(u64::from(value))
    }

    pub(super) fn set_foldcolumn(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u8>() else { return false };
        if value > 9 {
            return false;
        }
        self.window.view_options.foldcolumn = u64::from(value);
        true
    }

    pub(super) fn set_signcolumn(&mut self, value: &str) -> bool {
        if !matches!(value, "yes" | "auto" | "no" | "number") {
            return false;
        }
        self.window.view_options.signcolumn = value.into();
        true
    }

    pub(super) fn set_scrolloff(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u32>() else { return false };
        self.window.view_options.scrolloff = u64::from(value);
        true
    }

    pub(super) fn set_side_margin(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u32>() else { return false };
        self.window.view_options.side_margin = u64::from(value);
        true
    }

    pub(super) fn set_columns(&mut self, value: &str) -> bool {
        let Some(columns) = columns(value) else { return false };
        self.window.view_options.colorcolumn = columns;
        true
    }

    pub(super) fn set_blanks(&mut self, value: &str) -> bool {
        let mut blanks = self.window.view_options.listchars.clone();
        if !value.split(',').all(|item| blank_item(&mut blanks, item)) {
            return false;
        }
        self.window.view_options.listchars = blanks;
        true
    }
}

fn blank_item(blanks: &mut Listchars, item: &str) -> bool {
    let Some((name, value)) = item.split_once(':') else { return false };
    let blank = match name {
        "space" => &mut blanks.space,
        "trail" => &mut blanks.trail,
        "tab" => &mut blanks.tab,
        "eol" | "lf" => &mut blanks.lf,
        "crlf" => &mut blanks.crlf,
        _ => return false,
    };
    if value == "none" || value == "color" {
        blank.mode = u8::from(value == "color") * 2;
        return true;
    }
    if !valid_glyph(value, name == "tab") {
        return false;
    }
    *blank = Blank { mode: 1, glyph: value.into(), style: blank.style };
    true
}

// shortcut: scalar widths until grid and motions own grapheme cells.
fn valid_glyph(glyph: &str, tab: bool) -> bool {
    let valid = |c: char| !c.is_control() && width(c) > 0;
    let cells: usize = glyph.chars().map(width).sum();
    !glyph.is_empty()
        && glyph.len() <= 16
        && glyph.chars().all(valid)
        && cells <= 2
        && if tab {
            glyph.chars().all(|c| width(c) == 1)
        } else {
            glyph.chars().count() == 1
        }
}

fn columns(value: &str) -> Option<Vec<u64>> {
    let mut columns = Vec::new();
    for item in value.split(',').filter(|_| !value.is_empty()) {
        let column = u64::from(item.parse::<u32>().ok()?);
        if column == 0 || columns.contains(&column) || columns.len() == 64 {
            return None;
        }
        columns.push(column);
    }
    Some(columns)
}

pub fn blanks_text(blanks: &Listchars) -> String {
    let items = [
        ("space", &blanks.space),
        ("trail", &blanks.trail),
        ("tab", &blanks.tab),
        ("eol", &blanks.lf),
        ("crlf", &blanks.crlf),
    ];
    items
        .iter()
        .map(|(name, blank)| {
            let value = match blank.mode {
                0 => "none",
                2 => "color",
                _ => &blank.glyph,
            };
            alloc::format!("{name}:{value}")
        })
        .collect::<Vec<_>>()
        .join(",")
}
