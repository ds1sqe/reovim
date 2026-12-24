//! A forced quit throws away only changes nobody asked to save: it runs
//! after the save that is running.

use reovim_client_api::draft;
use reovim_plugin_vim::Effect;
use reovim_text_api::{SAVE_CANCELLED, history::Current};

use super::{
    Calls, Content, E212, Editor, Error, Quit, Rd, Rights, SAVE_STATUS_BYTES,
    String, Writing, decode, file_error, format, ops, publish, status,
};
use crate::mount::all_sent;
use crate::{ROOT, bufferlist, cell, changes, draft_source};

/// What the files have of a text.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Text {
    Saved,
    /// The running save writes it.
    Saving,
    /// A quit would lose it.
    Changed,
}

/// Whether a running save ends before this quit. A text that the save
/// writes does not hold it up then.
pub const fn runs_after_save(how: Quit) -> bool {
    how.forced() || matches!(how, Quit::Ask | Quit::All(false))
}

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
            return self.quit_waits(how);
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
        let plain = !how.forced() && runs_after_save(how);
        let saving = plain && self.saving_all(ctx)?;
        if plain
            && self.unsaved(ctx)?
            && !(saving
                && self.text_state(ctx, self.stay()?.draft)? == Text::Saving)
        {
            self.fails(&self.unsaved_word(ctx)?);
            return Ok(());
        }
        if saving {
            // Only the end of the save tells whether the text is on disk.
            // It asks again, also where the Server cannot answer now.
            return match self.guard_quit(ctx, how) {
                Ok(true) => Ok(()),
                Ok(false) | Err(Error::Busy) => self.quit_waits(how),
                Err(error) => Err(error),
            };
        }
        if self.save_awaited() {
            return self.quit_after(how);
        }
        if self.guard_end(ctx, how)? {
            return Ok(());
        }
        // Leave the draft intact until its job can publish to it.
        let draft = self.stay()?.draft;
        if force && self.installing() != Some(draft) && self.unsaved(ctx)? {
            self.discard_at_exit(ctx, draft)?;
        }
        self.ended(ctx, how)
    }

    /// Run this quit once the save has ended, also one that a Ctrl-C had
    /// stopped waiting for. A save that fails drops it.
    fn quit_waits(&self, how: Quit) -> Result<(), Error> {
        let mut writing = self.writing.borrow_mut();
        writing.as_mut().ok_or(Error::Closed)?.let_go = false;
        self.held_quit.set(Some(how));
        Ok(())
    }

    pub(super) fn quit_after(&self, how: Quit) -> Result<(), Error> {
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
        if self.writing.borrow().is_some() {
            // Nobody knows yet whether that one is written.
            return Ok(());
        }
        if self.guard_end(ctx, Quit::WriteAll(bang))? {
            return Ok(());
        }
        self.ended(ctx, Quit::WriteAll(bang))
    }

    /// [`Self::guard_quit`] for a quit with no save to wait for. While
    /// the Server cannot answer, the quit waits and asks again.
    pub(super) fn guard_end(
        &self,
        ctx: &dyn Calls,
        how: Quit,
    ) -> Result<bool, Error> {
        if !how.forced() && self.stays_to_tell(ctx)? {
            return Ok(true);
        }
        let guarded = self.guard_quit(ctx, how).and_then(|asked| {
            Ok(asked || !how.forced() && self.last_to_leave(ctx)?)
        });
        match guarded {
            Err(Error::Busy) => {
                self.leaving.set(Some(how));
                Ok(true)
            }
            answer => answer,
        }
    }

    fn guard_quit(&self, ctx: &dyn Calls, how: Quit) -> Result<bool, Error> {
        let current = self.stay()?.draft;
        Ok(self.repl_guard_origin(ctx, current, true)?
            || self.guard_others(ctx, current, Some(how))?
            || !how.forced() && self.guard_peers(ctx, how)?)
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
            return self.take_failed(ctx);
        };
        let name = self.write_name(ctx, &write);
        if !write.let_go && write.cancel(ctx) == Ok(true) {
            self.failed(ctx, &write, format!("{E212}: {SAVE_CANCELLED}"));
            return self.take_failed(ctx);
        }
        if write.unheard.is_some() && self.unanswered(ctx) {
            // That word may never come.
            self.unwritten.borrow_mut().unsure.push(name);
            return self.take_failed(ctx);
        }
        let look = || status(ctx, write.held, write.content);
        let (mut now, mut waiting) = (look(), true);
        while waiting && now.as_ref().is_ok_and(|now| !now.done) {
            waiting = wait();
            now = look();
        }
        let running = match now {
            Ok(now) if !now.done => format!("still saving {name}"),
            Ok(now) if now.error.is_empty() => {
                self.saved_after_all(ctx, &write);
                return self.take_failed(ctx);
            }
            Ok(now) => {
                let error = file_error(&write.named, &now.error);
                self.failed(ctx, &write, error);
                return self.take_failed(ctx);
            }
            // A signal also ends the link of an editor on a server.
            Err(_) if write.let_go && !wait() => format!("still saving {name}"),
            Err(_) => {
                self.unwritten.borrow_mut().unsure.push(name);
                return self.take_failed(ctx);
            }
        };
        let told = self.take_failed(ctx).map(|told| told + "\nreovim: ");
        Some(told.unwrap_or_default() + &running)
    }

    /// The file that the running save writes, as the messages name it.
    ///
    /// ```
    /// # use reovim_kernel_interface::Calls;
    /// # use reovim_plugin_vim_host::Editor;
    /// fn waits(editor: &Editor, ctx: &dyn Calls) -> Option<String> {
    ///     editor.saving_name(ctx).map(|name| format!("still saving {name}"))
    /// }
    /// ```
    pub fn saving_name(&self, ctx: &dyn Calls) -> Option<String> {
        let writing = self.writing.borrow();
        writing.as_ref().map(|write| self.write_name(ctx, write))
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

    /// Whether the text that began the running save needs no other one.
    fn saving_all(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(draft) = self.installing() else { return Ok(false) };
        Ok(self.text_state(ctx, draft)? == Text::Saving)
    }

    /// The change of `draft` that needs no other save than the running
    /// one: the one it writes, or a newer one that was given up.
    fn settled(&self, ctx: &dyn Calls, draft: Rd) -> Option<u64> {
        // A mounted view and its text are two drafts of one Buffer.
        let file = |rd| self.mounted_file(rd).map_or(rd, |(file, _)| file);
        let (held, given) = {
            let writing = self.writing.borrow();
            let write = writing.as_ref()?;
            write.draft().filter(|rd| file(*rd) == file(draft))?;
            (write.held, write.given)
        };
        given.or_else(|| {
            let bytes = ops::read(ctx, held, 0, SAVE_STATUS_BYTES).ok()?;
            let status: publish::Status = decode(&bytes).ok()?;
            Some(status.revision)
        })
    }

    /// Whether the text of `draft` is not in its file, or the running
    /// save writes another one over it.
    pub(crate) fn unsaved_draft(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        self.text_state(ctx, draft).map(|text| text != Text::Saved)
    }

    pub(crate) fn text_state(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<Text, Error> {
        // First, as reading the save can find it at its end.
        let settled = self.settled(ctx, draft);
        let state = |now: Current| match settled {
            Some(at) if at != now.head => Text::Changed,
            _ if now.head == now.published => Text::Saved,
            Some(_) => Text::Saving,
            None => Text::Changed,
        };
        let own = state(changes(ctx, draft)?);
        // A mounted view changes and saves the same Buffer.
        let Some(buffer) = self.buffer_of(draft).filter(|_| own != Text::Saved)
        else {
            return Ok(own);
        };
        let h = ctx.open(draft, Rights::READ | Rights::WRITE)?;
        let sent = draft::Call(&mut &*ctx, h).sync();
        ops::close(ctx, h)?;
        if sent.is_err() || !all_sent(ctx, draft)? {
            return Ok(Text::Changed);
        }
        changes(ctx, buffer).map(state)
    }

    pub(crate) fn other_unsaved(
        &self,
        ctx: &dyn Calls,
        skipped: impl Fn(Rd) -> bool,
        include_unnamed: impl Fn(Rd) -> bool,
    ) -> Result<Option<(Rd, Option<Rd>)>, Error> {
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let unsaved = |draft| {
            let source = draft_source(ctx, draft)?;
            let asked = bufferlist::listed(ctx, draft)?
                && (source.is_some() || include_unnamed(draft))
                && self.unsaved_here(ctx, draft)?;
            Ok(asked.then_some((draft, source)))
        };
        let drafts = ops::children(ctx, list)?.into_iter();
        let mut others = drafts.filter(|draft| !skipped(*draft));
        others.find_map(|draft| unsaved(draft).transpose()).transpose()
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
            write.given = Some(head);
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
        self.leaving.set(None);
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
        if let Some(later) = &self.start {
            return Ok(!later.sent);
        }
        // Named copies are fed and sealed here. Only the Buffer knows
        // whether its own stream has reached the seal.
        let Some(draft) = self.draft() else {
            return Ok(self.copy.is_some());
        };
        let h = ctx.open(draft, Rights::WRITE)?;
        let stopped = publish::Call(&mut ctx, h).cancel(self.job);
        ops::close(ctx, h)?;
        stopped
    }
}
