//! Minibuffer ownership and input capture before focus dispatch.

use super::{
    Calls, Editor, Effect, Error, Input, Mode, ROOT, Rd, Rights, TYPED,
    canonical_only, cell, minibuffer, ops, options, prompt, regions, sh,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

impl Editor {
    pub(super) fn interrupted_inputs(
        &self,
        ctx: &dyn Calls,
        cut: usize,
    ) -> Result<(), Error> {
        let inputs: Vec<_> = self.queue.borrow_mut().drain(..=cut).collect();
        for input in inputs {
            self.observed(&input);
            self.acknowledged(ctx, &input)?;
        }
        Ok(())
    }

    pub(super) fn acknowledged(
        &self,
        ctx: &dyn Calls,
        input: &Input,
    ) -> Result<(), Error> {
        if input.origin != TYPED || input.released {
            return Ok(());
        }
        let stay = self.stay()?;
        if stay.keyboard_pending.get() != 0 {
            stay.surface.region()?.acknowledge(ctx, 1)?;
            stay.keyboard_pending.set(stay.keyboard_pending.get() - 1);
        }
        Ok(())
    }

    pub(super) fn clear_inputs(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stay = self.stay()?;
        let pending = stay.keyboard_pending.get();
        if pending != 0 {
            stay.surface.region()?.acknowledge(ctx, pending)?;
            stay.keyboard_pending.set(0);
        }
        self.queue.borrow_mut().clear();
        Ok(())
    }

    pub(super) fn handover_inputs(&self) -> Result<(), Error> {
        self.queue.borrow_mut().retain(|input| input.origin != TYPED);
        self.stay()?.keyboard_pending.set(0);
        Ok(())
    }

    pub(super) fn observed(&self, input: &Input) {
        self.charged(input);
        let mut vim = self.vim.borrow_mut();
        match (input.origin, input.released, vim.recording()) {
            (TYPED, false, Some(_)) => {
                self.recorded.borrow_mut().push(input.press.key);
            }
            (TYPED, false, None) => self.recorded.borrow_mut().clear(),
            _ => (),
        }
        if vim.mode() == Mode::Command {
            vim.prompt_input(input.clone());
        } else {
            vim.consumed(input.clone());
        }
    }

    pub(super) fn routed(
        &self,
        mut ctx: &dyn Calls,
        input: Input,
    ) -> Result<bool, Error> {
        let rd = self.stay()?.cells.regions;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = regions::Call(&mut ctx, h).route(input);
        ops::close(ctx, h)?;
        match result {
            Err(error @ (Error::Invalid | Error::NoSpace)) => {
                self.refused_line(error);
                Ok(true)
            }
            result => result,
        }
    }

    fn refused_line(&self, error: Error) {
        let message = self.vim.borrow_mut().saying();
        if message.is_empty() {
            self.fails(&format!("E: input refused: {error:?}"));
            return;
        }
        self.fails(&message);
    }

    pub(super) fn perform_prompt(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let effect = self.prompt_effect.borrow_mut().take();
        match effect {
            Some(Effect::Command(command)) => {
                let result =
                    self.stale(ctx, None, |ctx| self.line(ctx, &command.line));
                let name = reovim_plugin_vim::ex_parts(&command.line).1;
                self.finish_effect(ctx, name, result)
            }
            Some(effect) => self.performed(ctx, effect),
            None => Ok(()),
        }
    }

    pub(super) fn ensure_prompt(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<(), Error> {
        if self.prompt_open.get() {
            return self.check_prompt(ctx);
        }
        let session = self
            .vim
            .borrow()
            .prompt_session()
            .map(|(label, text)| (label, String::from(text)));
        let Some((label, text)) = session else { return Ok(()) };
        let rd = cell::resolve(ctx, ROOT, "/self/minibuffer/line")?;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = minibuffer::Call(&mut ctx, h).open(minibuffer::Open {
            owner: self.stay()?.cells.prompt,
            prompt: label.to_string(),
            history: if label == ':' { "command" } else { "search" }.into(),
            text,
        });
        ops::close(ctx, h)?;
        result?;
        self.prompt_open.set(true);
        Ok(())
    }

    fn check_prompt(&self, ctx: &dyn Calls) -> Result<(), Error> {
        match cell::resolve(ctx, ROOT, "/self/minibuffer/line") {
            Ok(_) => Ok(()),
            Err(Error::Invalid | Error::Gone | Error::Closed) => {
                self.prompt_open.set(false);
                let effect = self.vim.borrow_mut().prompt_cancelled();
                self.performed(ctx, effect)
            }
            Err(error) => Err(error),
        }
    }

    fn active_prompt(&self) -> Result<char, Error> {
        if !self.prompt_open.get() {
            return Err(Error::Invalid);
        }
        self.vim
            .borrow()
            .prompt_session()
            .map(|(label, _)| label)
            .ok_or(Error::Invalid)
    }

    fn choices(
        &self,
        ctx: &dyn Calls,
        line: &str,
    ) -> Result<prompt::Completion, Error> {
        let shell = self.shell.borrow().clone();
        let Some((first, rest)) = line.split_once(' ') else {
            let found = sh::complete(ctx, &shell, line);
            let candidates = canonical_only(found.candidates);
            let vi = self.vim.borrow().shown("vi").as_deref() == Some("1\n");
            let form = match &candidates[..] {
                [one] if !vi => sh::form(ctx, &shell, one).unwrap_or_default(),
                _ => String::new(),
            };
            return Ok(prompt::Completion {
                text: line.into(),
                from: found.from as u64,
                candidates,
                form,
            });
        };
        let Some(name) = self.vims_own(ctx, first)? else {
            let found = sh::complete(ctx, &shell, line);
            return Ok(prompt::Completion {
                text: line.into(),
                from: found.from as u64,
                candidates: found.candidates,
                form: String::new(),
            });
        };
        let normalized = format!("{name} {rest}");
        let from = normalized.rfind(' ').map_or(0, |at| at + 1);
        let word = &normalized[from..];
        let candidates = match name {
            "set" => options(word),
            "write" | "xit" | "wq" | "edit" | "explore" => {
                self.names(ctx, word)
            }
            _ => Vec::new(),
        };
        Ok(prompt::Completion {
            text: normalized,
            from: from as u64,
            candidates,
            form: String::new(),
        })
    }
}

impl prompt::Api for Editor {
    fn changed(&self, _: &dyn Calls, _: Rd, text: String) -> Result<(), Error> {
        let label = self.active_prompt()?;
        if label != ':' && text.len() > 1024 {
            self.fails("E: search line refused: exceeds 1024 bytes");
            return Err(Error::Invalid);
        }
        let effect = self.vim.borrow_mut().prompt_changed(text);
        self.prompt_effect.replace(Some(effect));
        Ok(())
    }

    fn submit(&self, _: &dyn Calls, _: Rd, text: String) -> Result<(), Error> {
        let label = self.active_prompt()?;
        self.prompt_open.set(false);
        if label != ':' && text.len() > 1024 {
            let effect = self.vim.borrow_mut().prompt_cancelled();
            self.prompt_effect.replace(Some(effect));
            return Err(Error::Invalid);
        }
        let effect = self.vim.borrow_mut().prompt_submitted(text);
        self.prompt_effect.replace(Some(effect));
        Ok(())
    }

    fn cancel(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        self.active_prompt()?;
        self.prompt_open.set(false);
        let effect = self.vim.borrow_mut().prompt_cancelled();
        self.prompt_effect.replace(Some(effect));
        Ok(())
    }

    fn complete(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<prompt::Completion, Error> {
        if self.active_prompt()? != ':' {
            return Ok(prompt::Completion {
                text,
                from: 0,
                candidates: Vec::new(),
                form: String::new(),
            });
        }
        self.choices(ctx, &text)
    }
}
