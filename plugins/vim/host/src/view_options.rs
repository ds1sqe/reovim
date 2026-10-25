//! Read-only view options; set and init retain mutation ownership.

use crate::Editor;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{self, Blank, Listchars, Values};
use reovim_kernel_interface::{Calls, Error, Kind, Rd};
use reovim_sdk::sgr;

impl Editor {
    pub(super) fn publish_options(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stay = self.stay()?;
        let mut changed = false;
        for rd in stay.cells.options.keys() {
            changed |= self.publish_fact(ctx, &stay, *rd)?;
        }
        if changed {
            ctx.changed(stay.cells.options_root, Kind::Modify)?;
        }
        Ok(())
    }
}

impl view_options::Api for Editor {
    fn snapshot(&self, _: &dyn Calls, _: Rd) -> Result<Values, Error> {
        let vim = self.vim.borrow();
        let blank = |glyph: &str| Blank {
            mode: 1,
            glyph: glyph.into(),
            style: sgr::WHITESPACE,
        };
        Ok(Values {
            number: vim.shown("number").as_deref() == Some("1\n"),
            relativenumber: vim.shown("relativenumber").as_deref()
                == Some("1\n"),
            wrap: false,
            break_words: false,
            cursorline: false,
            colorcolumn: Vec::new(),
            scrolloff: 0,
            list: false,
            listchars: Listchars {
                space: blank("·"),
                tab: blank(">-"),
                lf: blank("$"),
                crlf: blank("^M"),
            },
            signcolumn: "auto".into(),
            foldlevel: 99,
            foldcolumn: 0,
        })
    }
}
