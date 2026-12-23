//! A forced quit throws away only changes nobody asked to save: it runs
//! after the save that is running.

use reovim_plugin_vim::Effect;

use reovim_text_api::SAVE_CANCELLED;

use super::{
    Calls, Content, E37, E212, Editor, Error, Quit, Rd, Rights, String,
    Writing, file_error, format, publish, status,
};
use crate::changes;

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

    /// Check this draft, then the remaining user drafts before exit.
    /// A forced quit can abandon this draft when following another edit.
    pub(crate) fn quit(&self, ctx: &dyn Calls, how: Quit) -> Result<(), Error> {
        // Typed keys wait in the queue. A script has no queue to wait in.
        if how.forced() && self.save_awaited() {
            self.held_quit.set(Some(how));
            return Ok(());
        }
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
        let force = how == Quit::Force;
        if matches!(how, Quit::Ask | Quit::Force)
            && (self.close_listing(ctx)? || self.close_split(ctx, force)?)
        {
            return Ok(());
        }
        if matches!(how, Quit::Ask | Quit::All(false)) && self.unsaved(ctx)? {
            self.fails(E37);
            return Ok(());
        }
        if self.save_awaited() {
            return self.quit_after(how);
        }
        if self.guard_quit(ctx, how)? {
            return Ok(());
        }
        // Leave the draft intact until its job can publish to it.
        let draft = self.stay()?.draft;
        if force && self.installing() != Some(draft) && self.unsaved(ctx)? {
            self.discard_at_exit(ctx, draft)?;
        }
        self.ended(ctx, how)
    }

    fn quit_after(&self, how: Quit) -> Result<(), Error> {
        self.writing.borrow_mut().as_mut().ok_or(Error::Closed)?.quit =
            Some(how);
        Ok(())
    }

    fn quit_written_all(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        if !self.save_all(ctx, bang)? {
            return Ok(());
        }
        if self.save_awaited() {
            return self.quit_after(Quit::WriteAll(bang));
        }
        if self.guard_quit(ctx, Quit::WriteAll(bang))? {
            return Ok(());
        }
        self.ended(ctx, Quit::WriteAll(bang))
    }

    pub(super) fn guard_quit(
        &self,
        ctx: &dyn Calls,
        how: Quit,
    ) -> Result<bool, Error> {
        let current = self.stay()?.draft;
        Ok(self.repl_guard_origin(ctx, current, true)?
            || self.guard_others(ctx, current, Some(how))?)
    }

    /// Take the forced quit that a script asked for during a save.
    pub(crate) fn run_held_quit(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(how) = self.held_quit.take() else { return Ok(false) };
        self.performed(ctx, Effect::Quit(how)).map(|()| true)
    }

    /// See the running write to its end after the editor has left, and
    /// answer what to tell of the files that were not written. A copy
    /// that is not complete yet ends here. `wait` runs between two
    /// looks. After `false` from it one last look follows.
    ///
    /// ```
    /// # use reovim_kernel_interface::Calls;
    /// # use reovim_plugin_vim_host::Editor;
    /// fn leave(editor: &Editor, ctx: &dyn Calls) -> u8 {
    ///     let failure = editor.finish_save(ctx, || true);
    ///     u8::from(failure.is_some())
    /// }
    /// ```
    pub fn finish_save(
        &self,
        ctx: &dyn Calls,
        mut wait: impl FnMut() -> bool,
    ) -> Option<String> {
        let Some(write) = self.writing.take() else {
            return self.take_failed();
        };
        let name = self.write_name(ctx, &write);
        if !write.let_go && write.cancel(ctx) == Ok(true) {
            self.failed(name, format!("{E212}: {SAVE_CANCELLED}"));
            return self.take_failed();
        }
        let look = || status(ctx, write.held, write.content);
        let (mut now, mut waiting) = (look(), true);
        while waiting && now.as_ref().is_ok_and(|now| !now.done) {
            waiting = wait();
            now = look();
        }
        let unsure = match now {
            Ok(now) if !now.done => format!("still saving {name}"),
            Ok(now) if now.error.is_empty() => {
                self.saved_after_all(ctx, &write);
                return self.take_failed();
            }
            Ok(now) => {
                self.failed(name, file_error(&write.named, &now.error));
                return self.take_failed();
            }
            // A signal also ends the link of an editor on a server.
            Err(_) if write.let_go && !wait() => format!("still saving {name}"),
            Err(_) => {
                format!("link gone, not known whether {name} was written")
            }
        };
        let told = self.take_failed().map(|told| told + "\nreovim: ");
        Some(told.unwrap_or_default() + &unsure)
    }

    /// The draft whose write has no result yet. A quit gets here during
    /// a write only after a Ctrl-C.
    pub(crate) fn installing(&self) -> Option<Rd> {
        self.writing.borrow().as_ref()?.draft()
    }

    /// A mounted view goes. The save that began in it goes on as one of
    /// `file`, the draft whose bytes it writes.
    pub(crate) fn save_goes_on(&self, view: Rd, file: Rd) {
        if self.installing() == Some(view)
            && let Some(write) = self.writing.borrow_mut().as_mut()
        {
            write.content = Content::Buffer(file);
        }
    }

    /// The draft that needs no other save than the running one. With a
    /// newer change it counts as changed, as it does with no save.
    pub(crate) fn saving_all(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Option<Rd>, Error> {
        let Some(draft) = self.installing() else { return Ok(None) };
        let settled = self.writing.borrow().as_ref().and_then(|w| w.settled);
        let head = changes(ctx, draft)?.head;
        Ok((settled == Some(head)).then_some(draft))
    }

    /// Give up what `draft` changed after its running write, once the
    /// write no longer needs it.
    pub(crate) fn discard_after_save(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        if self.installing() != Some(draft) {
            return Ok(false);
        }
        let head = changes(ctx, draft)?.head;
        if let Some(write) = self.writing.borrow_mut().as_mut() {
            write.settled = Some(head);
            write.discard = true;
        }
        Ok(true)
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
}

impl Writing {
    pub(crate) const fn draft(&self) -> Option<Rd> {
        match self.content {
            Content::Buffer(draft) => Some(draft),
            _ => None,
        }
    }

    /// Whether the write is stopped with the original file kept whole.
    pub(super) fn cancel(&self, mut ctx: &dyn Calls) -> Result<bool, Error> {
        // Named copies are fed and sealed here. Only the Buffer knows
        // whether its own stream has reached the seal.
        let Some(draft) = self.draft() else {
            return Ok(self.copy.is_some());
        };
        let h = ctx.open(draft, Rights::WRITE)?;
        let stopped = publish::Call(&mut ctx, h).cancel(self.job);
        super::ops::close(ctx, h)?;
        stopped
    }
}
