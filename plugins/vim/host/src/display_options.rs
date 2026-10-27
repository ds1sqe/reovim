//! Client-owned display options accessed through their shared cells.

use alloc::string::String;
use reovim_kernel_interface::{Calls, Error};
use reovim_plugin_vim::Effect;
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::Editor;

impl Editor {
    pub(super) fn set_options(
        &self,
        ctx: &dyn Calls,
        options: &str,
    ) -> Result<String, Error> {
        self.did(ctx, |_| Effect::Nothing)?;
        for word in options.split_whitespace() {
            self.set_option_word(ctx, word)?;
        }
        self.publish_hints(ctx)?;
        self.publish_options(ctx)?;
        Ok(self.vim.borrow_mut().saying())
    }

    fn set_option_word(
        &self,
        ctx: &dyn Calls,
        word: &str,
    ) -> Result<(), Error> {
        if self.vim.borrow().ringing() || self.display_option(ctx, word)? {
            return Ok(());
        }
        let effect = self.vim.borrow_mut().set(word);
        self.act(ctx, effect)
    }

    fn display_option(
        &self,
        ctx: &dyn Calls,
        word: &str,
    ) -> Result<bool, Error> {
        if self.scrollbar_option(ctx, word)?
            || self.kinetic_option(ctx, word)?
        {
            return Ok(true);
        }
        let (name, value) =
            word.split_once('=').map_or((word, None), |(n, v)| (n, Some(v)));
        let reset = matches!(name, "showtabline&" | "stal&");
        if !matches!(
            name,
            "showtabline"
                | "showtabline?"
                | "stal"
                | "stal?"
                | "showtabline&"
                | "stal&"
        ) {
            return Ok(false);
        }
        let rd = cell::resolve(
            ctx,
            ROOT,
            "/self/dev/display/0/options/showtabline",
        )?;
        if let Some(value) = value.or_else(|| reset.then_some("1")) {
            return self.set_tabline(ctx, rd, word, value).map(|()| true);
        }
        let value = String::from_utf8(ops::bytes(ctx, rd)?)
            .map_err(|_| Error::Invalid)?;
        self.says(&alloc::format!("  showtabline={}", value.trim()));
        Ok(true)
    }

    fn scrollbar_option(
        &self,
        ctx: &dyn Calls,
        word: &str,
    ) -> Result<bool, Error> {
        let value = match word {
            "scrollbar" | "scrollbar&" => Some("1"),
            "noscrollbar" => Some("0"),
            "scrollbar?" => None,
            _ => return Ok(false),
        };
        let rd =
            cell::resolve(ctx, ROOT, "/self/dev/display/0/options/scrollbar")?;
        if let Some(value) = value {
            ops::put(ctx, rd, value.as_bytes().to_vec())?;
            return Ok(true);
        }
        let value = ops::bytes(ctx, rd)?;
        let off = if value.trim_ascii() == b"0" { "no" } else { "" };
        self.says(&alloc::format!("  {off}scrollbar"));
        Ok(true)
    }

    fn kinetic_option(
        &self,
        ctx: &dyn Calls,
        word: &str,
    ) -> Result<bool, Error> {
        use reovim_client_api::windows::scrolling;
        use reovim_kernel_interface::Rights;
        let value = match word {
            "kinetic" => Some(true),
            "nokinetic" | "kinetic&" => Some(false),
            "kinetic?" => None,
            _ => return Ok(false),
        };
        let rd = cell::resolve(ctx, ROOT, "/self/dev/scrolling")?;
        let h = ctx.open(rd, Rights::READ.union(Rights::WRITE))?;
        let mut calls = ctx;
        let mut call = scrolling::Call(&mut calls, h);
        let result = match value {
            Some(value) => call.configure(value).map(|()| value),
            None => call.kinetic(),
        };
        let closed = ops::close(ctx, h);
        let enabled = result?;
        closed?;
        let shown = if enabled { "  kinetic" } else { "  nokinetic" };
        if value.is_none() {
            self.says(shown);
        }
        Ok(true)
    }

    fn set_tabline(
        &self,
        ctx: &dyn Calls,
        rd: reovim_kernel_interface::Rd,
        word: &str,
        value: &str,
    ) -> Result<(), Error> {
        match ops::put(ctx, rd, value.as_bytes().to_vec()) {
            Ok(_) => Ok(()),
            Err(Error::Invalid) => {
                self.fails(&alloc::format!("E474: Invalid argument: {word}"));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}
