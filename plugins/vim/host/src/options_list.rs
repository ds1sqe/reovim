//! Preview settings in the file window behind the read-only options list.

use alloc::{format, string::String, vec::Vec};
use reovim_client_api::{chrome::theme, draft};
use reovim_kernel_interface::{Calls, Error, Kind, Rd};
use reovim_plugin_vim::options::{OPTIONS, Opening, OptionSpec};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::{Editor, display_options, output::ListingKind};

pub struct Preview {
    vim: Opening,
    theme: theme::Theme,
    display: Vec<(&'static OptionSpec, String)>,
}

fn ordered() -> Vec<&'static OptionSpec> {
    let mut options: Vec<_> = OPTIONS.iter().collect();
    options.sort_unstable_by_key(|o| o.name);
    options
}

impl Editor {
    pub(super) fn opening_preview(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<Preview, Error> {
        let display = OPTIONS
            .iter()
            .filter(|s| s.client_owned() && s.name != "colorscheme")
            .map(|s| Ok((s, display_options::client_value(ctx, s.name)?)))
            .collect::<Result<_, Error>>()?;
        Ok(Preview {
            vim: self.vim.borrow().opening_options(origin)?,
            theme: display_options::current_theme(ctx)?,
            display,
        })
    }

    pub(super) fn restore_preview(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
        preview: Preview,
    ) -> Result<(), Error> {
        self.vim.borrow_mut().restore_options(preview.vim);
        for (spec, old) in preview.display {
            self.restore_client_value(ctx, spec, &old)?;
        }
        if display_options::current_theme(ctx)? != preview.theme {
            display_options::install_theme(ctx, preview.theme)?;
        }
        self.publish_origin(ctx, origin)
    }

    fn restore_client_value(
        &self,
        ctx: &dyn Calls,
        spec: &OptionSpec,
        old: &str,
    ) -> Result<(), Error> {
        if display_options::client_value(ctx, spec.name)? != old {
            display_options::write_client(ctx, spec.name, old)?;
            self.client_option_changed(ctx, spec)?;
        }
        Ok(())
    }

    fn publish_origin(&self, ctx: &dyn Calls, origin: Rd) -> Result<(), Error> {
        if let Some(stay) = self.stays.borrow().get(&origin).cloned() {
            self.publish_window_options(ctx, &stay)?;
        }
        Ok(())
    }

    pub(super) fn options_text(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<String, Error> {
        let mut text = String::new();
        for spec in ordered() {
            let value = self.option_value(ctx, origin, spec)?;
            text.push_str(&spec.feedback(&value, false));
            text.push('\n');
        }
        Ok(text)
    }

    pub(super) fn option_value(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
        spec: &OptionSpec,
    ) -> Result<String, Error> {
        if spec.client_owned() {
            return display_options::client_value(ctx, spec.name);
        }
        spec.read_at(&self.vim.borrow(), origin)?.ok_or(Error::Invalid)
    }

    pub(super) fn edit_option(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<(), Error> {
        if !self.stays.borrow().contains_key(&origin) {
            self.fails("The window that opened this listing has closed");
            return Ok(());
        }
        let row = self.vim.borrow().position().0;
        let options = ordered();
        let Some(spec) = options.get(row) else { return Ok(()) };
        let value = self.option_value(ctx, origin, spec)?;
        let word = if spec.boolean() {
            format!("{}!", spec.name)
        } else if spec.name == "colorscheme" {
            format!("colorscheme={}", next_scheme(ctx, &value)?)
        } else {
            let text = format!("set {}={value}", spec.name);
            let effect = self.vim.borrow_mut().command_prompt(text);
            return self.performed(ctx, effect);
        };
        let message = self.set_options(ctx, &word)?;
        if self.vim.borrow().ringing() {
            self.fails(&message);
        } else {
            self.says(&message);
        }
        Ok(())
    }

    pub(super) fn preview_origin(&self) -> Result<Option<Rd>, Error> {
        Ok(self.active_output()?.and_then(|(rd, kind)| {
            (kind == ListingKind::Options).then_some(rd)
        }))
    }

    pub(super) fn redraw_options(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<(), Error> {
        self.publish_origin(ctx, origin)?;
        let source = self.vim.borrow().source().ok_or(Error::Gone)?;
        let text = self.options_text(ctx, origin)?;
        let mut outputs = self.outputs.borrow_mut();
        let output = outputs.get_mut(&source).ok_or(Error::Gone)?;
        if output.text == text {
            return Ok(());
        }
        output.text = text;
        drop(outputs);
        ctx.changed(source, Kind::Modify)?;
        let mut calls = ctx;
        draft::Call(&mut calls, self.handle()?).reload()?;
        self.reloaded(ctx)
    }

    pub(super) fn keep_options(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
    ) -> Result<(), Error> {
        let source = self.vim.borrow().source().ok_or(Error::Gone)?;
        let preview = self
            .outputs
            .borrow_mut()
            .get_mut(&source)
            .and_then(|out| out.preview.take());
        let result = self.close_output(ctx, origin);
        if result.is_err()
            && let Some(out) = self.outputs.borrow_mut().get_mut(&source)
        {
            out.preview = preview;
        }
        result?;
        self.says("Options kept");
        Ok(())
    }
}

fn next_scheme(ctx: &dyn Calls, current: &str) -> Result<String, Error> {
    let root = cell::resolve(ctx, ROOT, "/self/dev/theme")?;
    let mut names = Vec::new();
    for rd in ops::children(ctx, root)? {
        names.push(crate::named(ctx, rd)?);
    }
    let first = names.first().ok_or(Error::Gone)?;
    let next = names
        .iter()
        .position(|s| s == current)
        .and_then(|i| names.get(i + 1))
        .unwrap_or(first);
    Ok(next.clone())
}
