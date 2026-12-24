//! Retain an unsaved scratch notebook while its REPL is shown.

use alloc::format;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::ops;

use super::{Binding, close_draft, output::live};
use crate::{Editor, NONE};

impl Editor {
    fn repl_origin(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<Option<Binding>, Error> {
        if !self.repl_buffer(draft) {
            return Ok(None);
        }
        let binding =
            self.repl.borrow().as_ref().ok_or(Error::Closed)?.binding.clone();
        if !binding.shared {
            return Ok(None);
        }
        match live(ctx, &binding) {
            Ok(()) => {}
            Err(Error::Closed) => return Ok(None),
            Err(error) => return Err(error),
        }
        if has_source(ctx, binding.rd)? {
            return Ok(None);
        }
        Ok(Some(binding))
    }

    pub(crate) fn repl_return_origin(
        &self,
        ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        let Some(binding) = self.repl_origin(ctx, self.stay()?.draft)? else {
            return Ok(false);
        };
        self.return_to_binding(ctx, &binding)
    }

    fn return_to_binding(
        &self,
        ctx: &dyn Calls,
        binding: &Binding,
    ) -> Result<bool, Error> {
        self.returning.set(Some(binding.rd));
        let result = self.shown(ctx, NONE, "vim", true, &binding.name, "");
        if !matches!(result, Ok(true)) {
            self.returning.set(None);
        }
        result
    }

    pub(crate) fn repl_guard_origin(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        follow: bool,
    ) -> Result<bool, Error> {
        let Some(binding) = self.repl_origin(ctx, draft)? else {
            return Ok(false);
        };
        if !self.unsaved_here(ctx, binding.rd)? {
            return Ok(false);
        }
        let name = self.file_name(ctx, binding.rd);
        let message =
            format!("E162: No write since last change for buffer {name}");
        self.fails(&message);
        if follow && self.return_to_binding(ctx, &binding)? {
            self.greeting.replace(Some(message));
        }
        Ok(true)
    }

    pub(crate) fn repl_close_origin(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<bool, Error> {
        let Some(binding) = self.repl_origin(ctx, self.stay()?.draft)? else {
            return Ok(false);
        };
        let number = ops::info(ctx, binding.rd)?.name.ok_or(Error::Invalid)?;
        if name != number {
            return Ok(false);
        }
        if !bang && self.unsaved_here(ctx, binding.rd)? {
            let name = self.short_name(ctx, binding.rd);
            self.fails(&format!(
                "E89: No write since last change for buffer {name} \
                 (add ! to override)",
            ));
            return Ok(true);
        }
        close_draft(ctx, binding.rd)?;
        self.vim.borrow_mut().forgot(binding.rd, None);
        Ok(true)
    }
}

fn has_source(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    match ops::lookup(ctx, draft, "source") {
        Ok(_) => Ok(true),
        Err(Error::Invalid | Error::Gone | Error::Unsupported) => Ok(false),
        Err(error) => Err(error),
    }
}
