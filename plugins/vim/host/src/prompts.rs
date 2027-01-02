//! Minibuffer ownership and input capture before focus dispatch.

use super::{
    Calls, Editor, Effect, Error, Input, Mode, ROOT, Rd, Rights, TYPED,
    canonical_only, cell, minibuffer, ops, options, prompt, regions, saves, sh,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use reovim_plugin_vim::ex_parts;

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

    /// Drop what waits behind a command that failed. What was typed while
    /// long work ran stays, as it does when typed after a shorter one.
    pub(super) fn clear_inputs(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.slices.carried.get() {
            self.queue.borrow_mut().retain(|input| input.origin == TYPED);
            return Ok(());
        }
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

    /// `input` as the line that has the keys answers it, if one does.
    pub(super) fn route(
        &self,
        mut ctx: &dyn Calls,
        input: Input,
    ) -> Result<bool, Error> {
        let rd = self.stay()?.cells.regions;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = regions::Call(&mut ctx, h).route(input);
        ops::close(ctx, h)?;
        result
    }

    pub(super) fn routed(
        &self,
        ctx: &dyn Calls,
        input: Input,
    ) -> Result<bool, Error> {
        match self.route(ctx, input) {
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
            Some(Effect::Command(command))
                if self.vim.borrow().mode() == Mode::Command =>
            {
                use reovim_client_api::windows::command_line;
                let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
                let h = ctx.open(manager, Rights::WRITE)?;
                let result = command_line::Call(&mut &*ctx, h).submit(
                    command_line::Line {
                        window: self.stay()?.window,
                        text: command.line,
                    },
                );
                ops::close(ctx, h)?;
                result?;
                self.accepted_line(ctx)
            }
            Some(effect) => self.prompt_result(ctx, effect),
            None => Ok(()),
        }
    }

    pub(super) fn accepted_line(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(text) = self.stay()?.command_line.take() else {
            return Ok(());
        };
        let mut vim = self.vim.borrow_mut();
        if vim.mode() != Mode::Command {
            vim.command_prompt(String::new());
        }
        let effect = vim.prompt_submitted(text);
        drop(vim);
        self.prompt_result(ctx, effect)
    }

    fn prompt_result(
        &self,
        ctx: &dyn Calls,
        effect: Effect,
    ) -> Result<(), Error> {
        let Effect::Command(command) = effect else {
            return self.performed_paged(ctx, effect);
        };
        self.slicing(&command.line, true);
        let result = self.stale(ctx, None, |ctx| self.line(ctx, &command.line));
        self.slices.asked.set(false);
        self.finish_effect(ctx, ex_parts(&command.line).1, result)?;
        self.drop_behind_lacking(ctx)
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
        // A range in front of a command is no part of its name.
        let (range, own, ..) = ex_parts(line);
        let ours = !range.is_empty() && self.vims_own(ctx, own)?.is_some();
        let range = if ours { range } else { "" };
        let command = line.split_once(range).map_or(line, |(_, rest)| rest);
        let Some((first, rest)) = command.trim_start().split_once(' ') else {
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
        let (own, bang) =
            first.strip_suffix('!').map_or((first, ""), |own| (own, "!"));
        let Some(name) = self.vims_own(ctx, own)? else {
            let found = sh::complete(ctx, &shell, line);
            return Ok(prompt::Completion {
                text: line.into(),
                from: found.from as u64,
                candidates: found.candidates,
                form: String::new(),
            });
        };
        let normalized = format!("{range}{name}{bang} {rest}");
        let rest = rest.trim_start();
        let word = match name {
            "write" | "update" => rest.strip_prefix(">>").unwrap_or(rest),
            "xit" | "exit" | "wq" | "edit" | "explore" => rest,
            _ => &rest[rest.rfind(' ').map_or(0, |at| at + 1)..],
        };
        // A file's name is all that is left, with the spaces in it.
        let word = word.trim_start();
        let from = normalized.len() - word.len();
        let mut candidates = match name {
            "set" => options(word),
            "write" | "update" | "xit" | "exit" | "wq" => {
                let begun = saves::file_name(word);
                let names = self.names(ctx, begun.as_deref().unwrap_or(word));
                names.iter().map(|name| saves::escaped(name)).collect()
            }
            "edit" | "explore" => self.names(ctx, word),
            _ => Vec::new(),
        };
        // A command drops a blank at the edge, so none names such a file.
        candidates.retain(|name| name.trim() == name);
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
        if self.directories.creating.get().is_some() {
            return Ok(());
        }
        let label = self.active_prompt()?;
        if label != ':' && text.len() > 1024 {
            self.fails("E: search line refused: exceeds 1024 bytes");
            return Err(Error::Invalid);
        }
        let effect = self.vim.borrow_mut().prompt_changed(text);
        self.prompt_effect.replace(Some(effect));
        Ok(())
    }

    fn submit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<(), Error> {
        if let Some(source) = self.directories.creating.take() {
            return self.directory_created(ctx, source, text);
        }
        let label = self.active_prompt()?;
        self.prompt_open.set(false);
        if label != ':' && text.len() > 1024 {
            let effect = self.vim.borrow_mut().prompt_cancelled();
            self.prompt_effect.replace(Some(effect));
            return Err(Error::Invalid);
        }
        let effect = if label == ':' && self.current_directory().is_some() {
            Effect::Command(reovim_plugin_vim::Command { line: text })
        } else {
            self.vim.borrow_mut().prompt_submitted(text)
        };
        self.prompt_effect.replace(Some(effect));
        Ok(())
    }

    fn cancel(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        if self.directories.creating.take().is_some() {
            return Ok(());
        }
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
        if self.directories.creating.get().is_some()
            || self.active_prompt()? != ':'
        {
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
