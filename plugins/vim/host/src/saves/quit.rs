//! Forced quits at a command boundary may interrupt an unsealed write.

use super::{
    Calls, Content, E37, Editor, Error, Quit, Rd, Rights, Writing, ops, publish,
};

impl Editor {
    /// Whether the command that ended the terminal was a forced quit.
    /// Closing one split does not end the terminal.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.forced_exit());
    /// ```
    #[must_use]
    pub const fn forced_exit(&self) -> bool {
        self.forced_exit.get()
    }

    pub(crate) fn quit_during_save(
        &self,
        ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        if self.queue.borrow().is_empty()
            && self.vim.borrow().binding_deadline().is_none()
        {
            return Ok(false);
        }
        self.read_facts(ctx)?;
        let now = crate::clock_now(ctx)?;
        let keys =
            self.vim.borrow().forced_quit_keys(&self.queue.borrow(), now);
        let Some(keys) = keys else { return Ok(false) };
        if keys.is_empty() {
            return self.ready_input(ctx);
        }
        if keys.start != 0 {
            self.interrupted_inputs(ctx, keys.start - 1)?;
        }
        // Only the real key and command handlers may decide to quit.
        let mut ready = true;
        for _ in keys {
            ready = ready && self.ready_input(ctx)?;
        }
        Ok(ready)
    }

    /// Check this draft, then the remaining user drafts before exit.
    /// A forced quit can abandon this draft when following another edit.
    pub(crate) fn quit(&self, ctx: &dyn Calls, how: Quit) -> Result<(), Error> {
        if how.forced() {
            return self.force_quit(ctx, how);
        }
        self.close_or_quit(ctx, how, None)
    }

    fn close_or_quit(
        &self,
        ctx: &dyn Calls,
        how: Quit,
        installing: Option<Rd>,
    ) -> Result<(), Error> {
        match how {
            Quit::Abort => return self.ended(ctx, how),
            Quit::All(true) => return self.discard_all(ctx),
            Quit::Write => return self.write_quit(ctx, "", false, true),
            Quit::WriteAll(bang) => return self.quit_written_all(ctx, bang),
            _ => {}
        }
        if matches!(how, Quit::Ask | Quit::Force)
            && !self.active_context(ctx, self.stay()?.as_ref())?
        {
            return Err(Error::Stale);
        }
        if how == Quit::Force && self.quit_pending(ctx)? {
            return Ok(());
        }
        // Leave the draft intact until its job can publish to it.
        let discard =
            how == Quit::Force && installing != Some(self.stay()?.draft);
        if matches!(how, Quit::Ask | Quit::Force)
            && (self.close_listing(ctx)? || self.close_split(ctx, discard)?)
        {
            return Ok(());
        }
        if matches!(how, Quit::Ask | Quit::All(false)) && self.unsaved(ctx)? {
            self.fails(E37);
            return Ok(());
        }
        if let Some(writing) = self.writing.borrow_mut().as_mut() {
            writing.quit = Some(how);
            return Ok(());
        }
        if self.guard_quit(ctx, how)? {
            return Ok(());
        }
        if discard && self.unsaved(ctx)? {
            self.discard_at_exit(ctx, self.stay()?.draft)?;
        }
        self.ended(ctx, how)
    }

    fn quit_written_all(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        if !self.save_all(ctx, bang)? {
            return Ok(());
        }
        if let Some(writing) = self.writing.borrow_mut().as_mut() {
            writing.quit = Some(Quit::WriteAll(bang));
            return Ok(());
        }
        if self.guard_quit(ctx, Quit::WriteAll(bang))? {
            return Ok(());
        }
        self.ended(ctx, Quit::WriteAll(bang))
    }

    /// The way out taken: the region ended, and this stay asked, so
    /// no line or key after runs over it.
    pub(crate) fn ended(
        &self,
        ctx: &dyn Calls,
        how: Quit,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        stay.surface.region()?.ends(ctx, u8::from(how == Quit::Abort))?;
        self.forced_exit.set(how.forced());
        stay.asked.set(true);
        self.repl_ending();
        Ok(())
    }

    fn force_quit(&self, ctx: &dyn Calls, how: Quit) -> Result<(), Error> {
        let Some(mut write) = self.writing.take() else {
            return self.close_or_quit(ctx, how, None);
        };
        let cancelled = match write.cancel(ctx) {
            Ok(cancelled) => cancelled,
            Err(error) => {
                self.writing.replace(Some(write));
                return Err(error);
            }
        };
        self.vim.borrow_mut().unpicked();
        if cancelled {
            let closed = ops::close(ctx, write.held);
            let result = self.close_or_quit(ctx, how, None);
            self.save_finished(ctx, reovim_text_api::SAVE_CANCELLED.into())?;
            return result.and(closed);
        }
        // The job still owns its result. Collect it if another window
        // remains, without running any more of the interrupted command.
        write.quit = None;
        write.batch = None;
        write.global = false;
        let result = self.close_or_quit(ctx, how, write.draft());
        self.writing.replace(Some(write));
        result
    }
}

impl Writing {
    pub(crate) const fn draft(&self) -> Option<Rd> {
        match self.content {
            Content::Buffer(draft) => Some(draft),
            _ => None,
        }
    }

    fn cancel(&self, mut ctx: &dyn Calls) -> Result<bool, Error> {
        // Named copies are fed and sealed here. Only the Buffer knows
        // whether its own stream has reached the seal.
        let Some(draft) = self.draft() else {
            return Ok(self.copy.is_some());
        };
        let h = ctx.open(draft, Rights::WRITE)?;
        let stopped = publish::Call(&mut ctx, h).cancel(self.job);
        ops::close(ctx, h)?;
        // A frame cannot wait for capture or ask the server to stop a
        // stream. Keep the actual result just as for a sealed write.
        match stopped {
            Err(Error::Busy) => Ok(false),
            result => result,
        }
    }
}
