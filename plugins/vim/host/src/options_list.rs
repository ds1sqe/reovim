//! Preview settings in the file window behind the read-only options list.

use alloc::{format, string::String, vec::Vec};
use reovim_client_api::{chrome::theme, draft};
use reovim_kernel_interface::{Calls, Error, Kind, Rd};
use reovim_plugin_vim::options::{OPTIONS, Opening, OptionSpec};

use crate::{Editor, display_options, output::ListingKind};

#[derive(Default)]
pub struct Preview(Vec<(&'static OptionSpec, Previous)>);

pub enum Previous {
    Vim(Opening),
    Theme(theme::Theme),
    Client(String),
}

fn ordered() -> Vec<&'static OptionSpec> {
    let mut options: Vec<_> = OPTIONS.iter().collect();
    options.sort_unstable_by_key(|o| o.name);
    options
}

impl Editor {
    pub(super) fn unpreviewed(
        &self,
        spec: &OptionSpec,
    ) -> Result<Option<Rd>, Error> {
        let source = self.vim.borrow().source().ok_or(Error::Gone)?;
        let outputs = self.outputs.borrow();
        let preview = outputs
            .get(&source)
            .and_then(|out| out.preview.as_ref())
            .ok_or(Error::Gone)?;
        Ok((!preview.0.iter().any(|(s, _)| s.name == spec.name))
            .then_some(source))
    }

    pub(super) fn remember_option(
        &self,
        source: Rd,
        spec: &'static OptionSpec,
        previous: Previous,
    ) -> Result<(), Error> {
        let mut outputs = self.outputs.borrow_mut();
        let preview = outputs
            .get_mut(&source)
            .and_then(|out| out.preview.as_mut())
            .ok_or(Error::Gone)?;
        preview.0.push((spec, previous));
        Ok(())
    }

    pub(super) fn restore_preview(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
        preview: Preview,
    ) -> Result<(), Error> {
        let mut result = Ok(());
        for (spec, old) in preview.0 {
            let restored = self.restore_value(ctx, spec, old);
            result = result.and(restored);
        }
        let published = self.publish_origin(ctx, origin);
        result.and(published)
    }

    fn restore_value(
        &self,
        ctx: &dyn Calls,
        spec: &OptionSpec,
        old: Previous,
    ) -> Result<(), Error> {
        match old {
            Previous::Vim(value) => {
                self.vim.borrow_mut().restore_option(value);
                Ok(())
            }
            Previous::Theme(theme) => {
                display_options::install_theme(ctx, theme)?;
                self.client_option_changed(ctx, spec)
            }
            Previous::Client(value) => {
                self.restore_client_value(ctx, spec, &value)
            }
        }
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
            text.push_str(&self.option_row(ctx, origin, spec)?);
            text.push('\n');
        }
        Ok(text)
    }

    fn option_row(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
        spec: &OptionSpec,
    ) -> Result<String, Error> {
        match self.option_value(ctx, origin, spec) {
            Ok(value) => Ok(spec.feedback(&value, false)),
            Err(_) if spec.client_owned() => {
                Ok(format!("{}: unavailable", spec.name))
            }
            Err(error) => Err(error),
        }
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
        let value = match self.option_value(ctx, origin, spec) {
            Ok(value) => value,
            Err(_) if spec.client_owned() => {
                self.fails(&format!("{}: unavailable", spec.name));
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let word = if spec.can_toggle() {
            format!("{}!", spec.name)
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
