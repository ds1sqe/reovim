//! Presentation values owned by set, shared through the typed snapshot.

use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{Blank, Listchars, Values};
use reovim_client_api::width;

use crate::Vim;

impl Vim {
    pub(super) fn default_option(&mut self, arg: &str) {
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        let name = name.strip_prefix("no").unwrap_or(name);
        let name = name.strip_suffix('&').unwrap_or(name);
        let source = &self.window.view_options;
        let target = &mut self.view_defaults;
        match name {
            "nu" | "number" => target.number = source.number,
            "rnu" | "relativenumber" => {
                target.relativenumber = source.relativenumber;
            }
            "wrap" => target.wrap = source.wrap,
            "lbr" | "linebreak" => target.break_words = source.break_words,
            "cul" | "cursorline" => target.cursorline = source.cursorline,
            "list" => target.list = source.list,
            "indentguides" => target.indentguides = source.indentguides,
            "scl" | "signcolumn" => {
                target.signcolumn.clone_from(&source.signcolumn);
            }
            "so" | "scrolloff" => target.scrolloff = source.scrolloff,
            "fdl" | "foldlevel" => target.foldlevel = source.foldlevel,
            "fdc" | "foldcolumn" => target.foldcolumn = source.foldcolumn,
            "ts" | "tabstop" => target.tabstop = source.tabstop,
            "sw" | "shiftwidth" => target.shiftwidth = source.shiftwidth,
            "fdm" | "foldmethod" => {
                target.foldmethod.clone_from(&source.foldmethod);
            }
            "fdi" | "foldignore" => {
                target.foldignore.clone_from(&source.foldignore);
            }
            "cc" | "colorcolumn" => {
                target.colorcolumn.clone_from(&source.colorcolumn);
            }
            "lcs" | "listchars" => {
                target.listchars.clone_from(&source.listchars);
            }
            _ => (),
        }
    }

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

    pub(crate) fn view_shown(&self, name: &str) -> Option<String> {
        shown_values(&self.window.view_options, name)
    }

    pub(crate) fn view_accepted(&mut self, arg: &str, accepted: bool) -> bool {
        if !accepted {
            self.refused(arg);
        }
        accepted
    }

    pub(crate) fn signcolumn_word(&mut self, word: &str) -> bool {
        match word {
            "fdm?" | "foldmethod?" => {
                self.say(alloc::format!(
                    "  foldmethod={}",
                    self.window.view_options.foldmethod
                ));
            }
            "fdi?" | "foldignore?" => {
                self.say(alloc::format!(
                    "  foldignore={}",
                    self.window.view_options.foldignore
                ));
            }
            "fdm&" | "foldmethod&" => {
                self.set_foldmethod("marker");
            }
            "fdi&" | "foldignore&" => {
                self.set_foldignore("#");
            }
            "ts?" | "tabstop?" => {
                self.say(alloc::format!(
                    "  tabstop={}",
                    self.window.view_options.tabstop
                ));
            }
            "sw?" | "shiftwidth?" => {
                self.say(alloc::format!(
                    "  shiftwidth={}",
                    self.window.view_options.shiftwidth
                ));
            }
            "ts&" | "tabstop&" => {
                self.set_tabstop("8");
            }
            "sw&" | "shiftwidth&" => {
                self.window.view_options.shiftwidth = 8;
            }
            "foldlevel?" | "fdl?" => {
                self.say(alloc::format!(
                    "  foldlevel={}",
                    self.window.view_options.foldlevel
                ));
            }
            "foldcolumn?" | "fdc?" => {
                self.say(alloc::format!(
                    "  foldcolumn={}",
                    self.window.view_options.foldcolumn
                ));
            }
            "foldlevel&" | "fdl&" => {
                let accepted = self.fold_level(Values::default().foldlevel);
                self.view_accepted(word, accepted);
            }
            "foldcolumn&" | "fdc&" => {
                self.window.view_options.foldcolumn = 0;
            }
            "signcolumn?" | "scl?" => {
                self.say(alloc::format!(
                    "  signcolumn={}",
                    self.window.view_options.signcolumn
                ));
            }
            "signcolumn&" | "scl&" => {
                self.window.view_options.signcolumn =
                    Values::default().signcolumn;
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn view_value(
        &mut self,
        name: &str,
        value: &str,
    ) -> Option<bool> {
        match name {
            "so" | "scrolloff" => Some(self.set_scrolloff(value)),
            "fdl" | "foldlevel" => Some(self.set_foldlevel(value)),
            "fdc" | "foldcolumn" => Some(self.set_foldcolumn(value)),
            "ts" | "tabstop" => Some(self.set_tabstop(value)),
            "sw" | "shiftwidth" => Some(self.set_shiftwidth(value)),
            "fdm" | "foldmethod" => Some(self.set_foldmethod(value)),
            "fdi" | "foldignore" => Some(self.set_foldignore(value)),
            "cc" | "colorcolumn" => Some(self.set_columns(value)),
            "lcs" | "listchars" => Some(self.set_blanks(value)),
            "scl" | "signcolumn" => Some(self.set_signcolumn(value)),
            _ => None,
        }
    }

    fn set_foldmethod(&mut self, value: &str) -> bool {
        if !matches!(value, "marker" | "indent" | "syntax") {
            return false;
        }
        if self.window.view_options.foldmethod != value {
            self.window.view_options.foldmethod = value.into();
            self.fold_settings_changed(true);
        }
        true
    }

    fn set_foldignore(&mut self, value: &str) -> bool {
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

    fn set_tabstop(&mut self, value: &str) -> bool {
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

    fn set_shiftwidth(&mut self, value: &str) -> bool {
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

    fn set_foldlevel(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u32>() else { return false };
        self.fold_level(u64::from(value))
    }

    fn set_foldcolumn(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u8>() else { return false };
        if value > 9 {
            return false;
        }
        self.window.view_options.foldcolumn = u64::from(value);
        true
    }

    fn set_signcolumn(&mut self, value: &str) -> bool {
        if !matches!(value, "yes" | "auto" | "no" | "number") {
            return false;
        }
        self.window.view_options.signcolumn = value.into();
        true
    }

    fn set_scrolloff(&mut self, value: &str) -> bool {
        let Ok(value) = value.parse::<u32>() else { return false };
        self.window.view_options.scrolloff = u64::from(value);
        true
    }

    fn set_columns(&mut self, value: &str) -> bool {
        let Some(columns) = columns(value) else { return false };
        self.window.view_options.colorcolumn = columns;
        true
    }

    fn set_blanks(&mut self, value: &str) -> bool {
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

pub fn shown_values(values: &Values, name: &str) -> Option<String> {
    let on = match name {
        "number" => values.number,
        "relativenumber" => values.relativenumber,
        "wrap" => values.wrap,
        "linebreak" => values.break_words,
        "cursorline" => values.cursorline,
        "list" => values.list,
        "indentguides" => values.indentguides,
        "foldmethod" => return Some(alloc::format!("{}\n", values.foldmethod)),
        "foldignore" => return Some(alloc::format!("{}\n", values.foldignore)),
        "tabstop" => return Some(alloc::format!("{}\n", values.tabstop)),
        "shiftwidth" => return Some(alloc::format!("{}\n", values.shiftwidth)),
        "foldlevel" => return Some(alloc::format!("{}\n", values.foldlevel)),
        "foldcolumn" => return Some(alloc::format!("{}\n", values.foldcolumn)),
        "scrolloff" => {
            return Some(alloc::format!("{}\n", values.scrolloff));
        }
        "signcolumn" => return Some(alloc::format!("{}\n", values.signcolumn)),
        "colorcolumn" => {
            let columns: Vec<_> = values
                .colorcolumn
                .iter()
                .map(alloc::string::ToString::to_string)
                .collect();
            return Some(alloc::format!("{}\n", columns.join(",")));
        }
        _ => return None,
    };
    Some(alloc::format!("{}\n", u8::from(on)))
}
