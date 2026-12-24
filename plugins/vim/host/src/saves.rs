//! Every Vim write starts a job; completion is pumped on later frames.
//! Input stays queued through every candidate in a write-all batch.
//! Range jobs replace bytes without changing a Buffer's published revision.

mod all;
mod copies;
mod quit;
mod starting;
mod stop;
pub use quit::{Text, runs_after_save};
#[cfg(test)]
mod tests;
use super::source_names::Named;
use super::write_targets::Destination;
use all::{Batch, advance};
use alloc::string::String;
use alloc::vec::Vec;
use copies::CopyJob;
use core::fmt::Write as _;
use reovim_kernel_interface::Rights;
use reovim_sdk::store;
use reovim_text_api::{SAVE_STATUS_BYTES, write_guard};
use starting::{Begun, Later};
pub use stop::Unwritten;

use super::{
    Calls, E32, E37, E212, Editor, Error, Handle, Quit, Rd, decode, format,
    needs_eol, ops, publish, refused, rooted, text,
};

fn start_draft(
    mut ctx: &dyn Calls,
    h: Handle,
    rd: Rd,
    bang: bool,
    target: Option<Rd>,
) -> Result<Rd, Error> {
    let apis = ops::info(ctx, rd)?.apis;
    if apis.contains(&reovim_text_api::pages::hash())
        || !apis.contains(&text::hash())
    {
        return start_source(ctx, h, &apis, bang);
    }
    let bytes = ops::whole(ctx, h)?;
    if needs_eol(&bytes) {
        let at = bytes.len() as u64;
        if apis.contains(&reovim_client_api::outside::hash()) {
            reovim_client_api::outside::Call(&mut ctx, h).finish_line(at)?;
        } else {
            text::Call(&mut ctx, h).replace(text::Edit {
                at,
                len: 0,
                text: String::from("\n"),
            })?;
        }
    }
    if let Some(target) = target {
        let guarded = !bang;
        return publish::Call(&mut ctx, h).start_save_as(publish::SaveAs {
            expected: 0,
            target,
            guarded,
        });
    }
    start_source(ctx, h, &apis, bang)
}

/// Nanoseconds a message stands on the row.
const NOTICE: u64 = 3_000_000_000;

/// When a message said now leaves the row.
fn notice(ctx: &dyn Calls) -> Option<u64> {
    crate::clock_now(ctx).ok().map(|now| now + NOTICE)
}

const CHANGED: &str = concat!(
    "WARNING: The file has been changed since reading it!!! ",
    "(add ! to override)"
);

pub fn start_source(
    mut ctx: &dyn Calls,
    h: Handle,
    apis: &[super::Hash],
    bang: bool,
) -> Result<Rd, Error> {
    if !bang && apis.contains(&write_guard::hash()) {
        return write_guard::Call(&mut ctx, h).start(0);
    }
    publish::Call(&mut ctx, h).start_save(0)
}

#[derive(Clone, Copy)]
pub enum Content {
    Buffer(Rd),
    Partial,
    Bytes(Rd),
    New(bool),
}

pub struct Writing {
    job: Rd,
    held: Handle,
    named: Named,
    copy: Option<CopyJob>,
    /// How to ask again for a job that could not start yet. Until then
    /// `job` and `held` name nothing.
    start: Option<Later>,
    /// The clock at which the message `writing` leaves the row, until
    /// then. The bar says it afterwards.
    notice: Option<u64>,
    content: Content,
    made: Option<String>,
    batch: Option<Batch>,
    target: Option<Rd>,
    refusal: Option<&'static str>,
    quit: Option<Quit>,
    pub(super) global: bool,
    /// Ctrl-C ended the wait. Only the result is still to come.
    let_go: bool,
    /// A forced quit gave up the changes after this write, up to here.
    /// They go once it has ended.
    given: Option<u64>,
    /// It saves text another Client made.
    theirs: bool,
}

enum Overwrite {
    Ordinary,
    Staged,
    Refused,
}

pub fn advice(mut ctx: &dyn Calls, rd: Rd) -> Result<&'static str, Error> {
    use reovim_client_api::outside;
    if !ops::info(ctx, rd)?.apis.contains(&outside::hash()) {
        return Ok(":e! takes theirs");
    }
    let h = ctx.open(rd, Rights::READ)?;
    let result = outside::Call(&mut ctx, h).can_overwrite();
    ops::close(ctx, h)?;
    match result {
        Ok(true) => Ok(":w! keeps mine, :e! takes theirs"),
        Err(Error::Invalid | Error::NoSpace) => {
            Ok(":w NAME saves a copy, :e! takes theirs")
        }
        Ok(false) | Err(Error::Busy | Error::Unsupported) => {
            Ok(":e! takes theirs")
        }
        Err(error) => Err(error),
    }
}

impl Editor {
    fn prepare_overwrite(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
    ) -> Result<Overwrite, Error> {
        use reovim_client_api::outside;
        if !ops::info(ctx, rd)?.apis.contains(&outside::hash()) {
            return Ok(Overwrite::Ordinary);
        }
        let message = match outside::Call(&mut ctx, h).overwrite(true) {
            Ok(false) => return Ok(Overwrite::Ordinary),
            Ok(true) => return Ok(Overwrite::Staged),
            Err(Error::Invalid) => "Cannot overwrite: text is not valid UTF-8",
            Err(Error::Busy) => "Cannot overwrite while a change is pending",
            Err(Error::NoSpace) => "Draft too large to overwrite in one change",
            Err(Error::Unsupported) => "Cannot overwrite from a stale view",
            Err(error) => return Err(error),
        };
        self.fails(message);
        Ok(Overwrite::Refused)
    }

    pub(super) fn check_window_write(
        &self,
        refusal: &'static str,
    ) -> Result<(), Error> {
        if let Some(write) = self.writing.borrow_mut().as_mut()
            && !write.let_go
        {
            write.refusal = Some(refusal);
            self.says(refusal);
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(super) fn reset_finished_save(&self) {
        let mut state = self.save_state.borrow_mut();
        if state.phase != "running" {
            state.phase = "idle".into();
            state.directory.clear();
            state.error.clear();
        }
    }

    /// Poll for a save result at the busy rate while a write runs.
    /// A remote Server cannot wake this editor when the write ends.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// editor.poll_writes(true);
    /// assert!(!editor.waiting());
    /// ```
    pub fn poll_writes(&self, on: bool) {
        self.write_poll.set(on);
    }

    /// Whether typed keys wait for a save, this editor's or one that its
    /// quit waits for.
    pub(super) fn save_waiting(&self) -> bool {
        if self.leaving.get().is_some() {
            return true;
        }
        let writing = self.writing.borrow();
        let Some(write) = writing.as_ref() else { return false };
        if write.let_go {
            return false;
        }
        if self.held_quit.get().is_some()
            || write.quit.is_some()
            || write.global
            || write.batch.is_some()
            || write.target.is_some()
            || !matches!(write.content, Content::Buffer(_))
        {
            return true;
        }
        let key = self
            .queue
            .borrow()
            .front()
            .and_then(|queued| crate::Key::of(queued.press.key));
        !key.is_some_and(|key| self.vim.borrow().background_key(key))
    }

    pub(super) fn write_quit(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
        only_changed: bool,
    ) -> Result<(), Error> {
        if self.close_listing(ctx)? {
            return Ok(());
        }
        if self.active_output()?.is_some() {
            return self.close_output(ctx);
        }
        if !self.repl_writable() {
            return self.save_asked(ctx, path, Ok(false)).map(drop);
        }
        let stay = self.stay()?;
        if only_changed
            && stay.modifiable
            && !self.unsaved_draft(ctx, stay.draft)?
        {
            return self.finish_quit(ctx, Quit::Write);
        }
        if self.save(ctx, path, bang)? {
            self.writing.borrow_mut().as_mut().ok_or(Error::Closed)?.quit =
                Some(Quit::Write);
        }
        Ok(())
    }

    /// `:w`, or `:w PATH` with a path.
    pub(super) fn save(
        &self,
        ctx: &dyn Calls,
        path: &str,
        bang: bool,
    ) -> Result<bool, Error> {
        let named = |path: String| self.start_write_as(ctx, &path, bang);
        let started = match path {
            "" => self.start_write(ctx, bang),
            typed => self.written_here(ctx, typed).map_or(Ok(false), named),
        };
        self.save_asked(ctx, path, started)
    }

    fn start_write(&self, ctx: &dyn Calls, bang: bool) -> Result<bool, Error> {
        if self.vim.borrow().source().is_some() {
            return self.start_job(ctx, None, bang, None);
        }
        let Some(name) = self.stay()?.name.clone() else {
            self.fails(E32);
            return Ok(false);
        };
        self.start_write_as(ctx, &rooted(&name), bang)
    }

    fn start_write_as(
        &self,
        ctx: &dyn Calls,
        name: &str,
        bang: bool,
    ) -> Result<bool, Error> {
        // Resolving a new name can already make its directories.
        if self.save_unfinished() {
            return Ok(false);
        }
        let Some(dest) = self.admitted(ctx, self.stay()?.draft, name, bang)
        else {
            return Ok(false);
        };
        let source = self.vim.borrow().source();
        if source.is_some_and(|rd| dest != Destination::Existing(rd)) {
            return self.copy_draft(ctx, name, dest);
        }
        let Some((target, made)) = self.resolve_target(ctx, name, bang, dest)
        else {
            return Ok(false);
        };
        self.start_job(ctx, source.is_none().then_some(target), bang, made)
    }

    fn start_job(
        &self,
        mut ctx: &dyn Calls,
        target: Option<Rd>,
        bang: bool,
        made: Option<String>,
    ) -> Result<bool, Error> {
        if self.save_unfinished() {
            return Ok(false);
        }
        let stay = self.stay()?;
        self.save_capacity()?;
        if !self.asked_again(ctx)? {
            return self.refused_with(ctx, refused::NOT_WRITTEN.into());
        }
        let overwrite = if bang && target.is_none() {
            self.prepare_overwrite(ctx, stay.draft, stay.h)?
        } else {
            Overwrite::Ordinary
        };
        match overwrite {
            Overwrite::Refused => return Ok(false),
            Overwrite::Ordinary => self.fixing(ctx)?,
            Overwrite::Staged => {
                let mut vim = self.vim.borrow_mut();
                // The Client already included this edit in the replacement.
                drop(vim.fixed_eol());
                // One state holds what was refused, edit by edit.
                vim.dropped();
            }
        }
        let started =
            match target {
                None => start_source(
                    ctx,
                    stay.h,
                    &ops::info(ctx, stay.draft)?.apis,
                    bang,
                ),
                Some(target) => publish::Call(&mut ctx, stay.h).start_save_as(
                    publish::SaveAs { expected: 0, target, guarded: !bang },
                ),
            };
        self.watch_job(ctx, started, target, Content::Buffer(stay.draft), made)
    }

    pub(super) fn start_bytes(
        &self,
        ctx: &dyn Calls,
        target: Rd,
        bytes: Vec<u8>,
    ) -> Result<bool, Error> {
        if self.save_unfinished() {
            return Ok(false);
        }
        self.save_capacity()?;
        let stay = self.stay()?;
        if Some(target) == self.vim.borrow().source()
            && ops::info(ctx, stay.draft)?.apis.contains(&write_guard::hash())
        {
            let start = starting::partial(stay.h, bytes);
            return self.begin(
                ctx,
                start,
                Content::Partial,
                Some(target),
                None,
            );
        }
        let start = starting::whole(target, bytes);
        self.begin(ctx, start, Content::Bytes(target), None, None)
    }

    fn other_target(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        bang: bool,
    ) -> Option<(Option<Rd>, Option<String>)> {
        let Some(name) = self.intended(draft) else {
            return Some((None, None));
        };
        let path = rooted(&name);
        let dest = self.admitted(ctx, draft, &path, bang)?;
        let (target, made) = self.resolve_target(ctx, &path, bang, dest)?;
        Some((Some(target), made))
    }

    pub(super) fn start_other(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        bang: bool,
    ) -> Result<bool, Error> {
        self.save_capacity()?;
        let Some((target, made)) = self.other_target(ctx, draft, bang) else {
            return Ok(false);
        };
        let h = ctx.open(draft, Rights::READ.union(Rights::WRITE))?;
        if bang
            && target.is_none()
            && matches!(
                self.prepare_overwrite(ctx, draft, h)
                    .inspect_err(|_| ops::shut(ctx, &[h]))?,
                Overwrite::Refused
            )
        {
            ops::close(ctx, h)?;
            return Ok(false);
        }
        let started = start_draft(ctx, h, draft, bang, target);
        let _ = ops::close(ctx, h);
        self.watch_job(ctx, started, target, Content::Buffer(draft), made)
    }

    fn watch_job(
        &self,
        ctx: &dyn Calls,
        started: Result<Rd, Error>,
        target: Option<Rd>,
        content: Content,
        made: Option<String>,
    ) -> Result<bool, Error> {
        let started = self.start_or_lost(ctx, started, content)?;
        if matches!(started, Ok(Rd::NONE)) {
            let named = self.named(ctx, target, content);
            self.fails(&file_error(&named, reovim_text_api::SOURCE_CHANGED));
            return Ok(false);
        }
        self.save_started(ctx)?;
        let job = match started {
            Ok(job) => job,
            Err(error) => {
                return self.refused_draft(ctx, content, target, error);
            }
        };
        let held = match ops::watch(ctx, job) {
            Ok(held) => held,
            Err(error) => {
                self.candidate_refused(ctx, format!("{error:?}"))?;
                return Err(error);
            }
        };
        if matches!(content, Content::Buffer(_)) {
            let captured: publish::Status =
                decode(&ops::read(ctx, held, 0, SAVE_STATUS_BYTES)?)?;
            self.draining.set(self.draining.get() || captured.revision == 0);
        }
        let begun = Begun { job, held, copy: None };
        self.track(ctx, Ok(begun), content, target, made);
        Ok(true)
    }

    fn track(
        &self,
        ctx: &dyn Calls,
        begun: Result<Begun, Later>,
        content: Content,
        target: Option<Rd>,
        made: Option<String>,
    ) {
        let (Begun { job, held, copy }, start) = match begun {
            Ok(begun) => (begun, None),
            Err(start) => (Begun::NONE, Some(start)),
        };
        let named = self.named(ctx, target, content);
        let theirs = matches!(content, Content::Buffer(draft)
            if super::peers::theirs(ctx, draft) == Ok(true));
        self.writing.replace(Some(Writing {
            job,
            held,
            named,
            copy,
            start,
            notice: notice(ctx),
            made,
            content,
            target,
            batch: None,
            refusal: None,
            quit: None,
            global: false,
            let_go: false,
            given: None,
            theirs,
        }));
        self.says("writing");
    }

    fn directory_refused(
        &self,
        ctx: &dyn Calls,
        line: String,
    ) -> Result<bool, Error> {
        self.fails(&line);
        self.candidate_refused(ctx, line)?;
        Ok(false)
    }

    /// The file that a write goes to, if it is there.
    fn written_to(
        &self,
        ctx: &dyn Calls,
        content: Content,
        target: Option<Rd>,
    ) -> Option<Rd> {
        target.or_else(|| match content {
            Content::Buffer(draft) => {
                super::draft_source(ctx, draft).ok().flatten()
            }
            Content::Partial => self.vim.borrow().source(),
            Content::Bytes(rd) => Some(rd),
            Content::New(_) => None,
        })
    }

    fn refused_draft(
        &self,
        ctx: &dyn Calls,
        content: Content,
        target: Option<Rd>,
        error: Error,
    ) -> Result<bool, Error> {
        if let Content::Buffer(rd) = content
            && error == Error::NoSpace
            && refused::holds(ctx, rd)?
        {
            self.sync(ctx)?;
            let message = self.not_written_word(ctx, rd)?;
            return self.refused_with(ctx, message);
        }
        let target = self.written_to(ctx, content, target);
        self.refused_save(ctx, target, error)
    }

    fn refused_save(
        &self,
        ctx: &dyn Calls,
        target: Option<Rd>,
        error: Error,
    ) -> Result<bool, Error> {
        if error == Error::Stale {
            self.candidate_refused(ctx, format!("{error:?}"))?;
            return Err(error);
        }
        let message = self.write_refusal(ctx, target, &format!("{error:?}"));
        self.refused_with(ctx, message)
    }

    fn refused_with(
        &self,
        ctx: &dyn Calls,
        message: String,
    ) -> Result<bool, Error> {
        self.fails(&message);
        self.candidate_refused(ctx, message)?;
        Ok(false)
    }

    fn candidate_refused(
        &self,
        ctx: &dyn Calls,
        message: String,
    ) -> Result<(), Error> {
        if self.starting_candidate.get() {
            return Ok(());
        }
        self.save_finished(ctx, message)
    }

    fn save_error(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
        cause: &str,
    ) -> Result<String, Error> {
        if cause != "Stale" {
            return Ok(self.failed_line(ctx, write, cause));
        }
        // The text went during the save: a large file was written in
        // place, or a Client changed what a view shows.
        let current = self.stay()?.draft;
        let draft = match write.content {
            Content::Buffer(draft) => draft,
            _ => current,
        };
        self.stale_line(ctx, (draft != current).then_some(draft))
    }

    fn failed_line(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
        cause: &str,
    ) -> String {
        let target = self.written_to(ctx, write.content, write.target);
        match target.filter(|rd| reovim_text_api::special(ctx, *rd)) {
            Some(_) => self.write_refusal(ctx, target, cause),
            None => file_error(&write.named, cause),
        }
    }

    pub(super) fn poll_save(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.outlast_notice(ctx);
        if !self.started(ctx)? {
            return Ok(());
        }
        let job = self
            .writing
            .borrow_mut()
            .as_mut()
            .map(|write| (write.held, write.content, write.copy.take()));
        let Some((held, content, copy)) = job else {
            return self.view_saved(ctx);
        };
        let unsealed_copy = copy.is_some();
        let result = copy.map_or_else(
            || status(ctx, held, content),
            |job| self.advance_copy(ctx, held, content, job),
        );
        if matches!(&result, Ok(status) if !status.done) {
            return Ok(());
        }
        let write = self.writing.borrow_mut().take().ok_or(Error::Closed)?;
        if result.is_err() && self.unsure(ctx, &self.write_name(ctx, &write)) {
            return Ok(());
        }
        let closed = ops::close(ctx, write.held);
        // Invalid can also mean bad data. Only a missing LINK handle
        // confirms the unfinished copy ended with its connection.
        if unsealed_copy
            && matches!(result, Err(Error::Invalid))
            && closed == Err(Error::Invalid)
        {
            let message = format!("{E212}: Link lost, copy not written");
            return self.failed_job(ctx, write, message);
        }
        // Only the destination's status reports a taken name.
        // Reading a mounted source can itself fail with Stale.
        if let (Content::New(force), Ok(status)) = (content, &result)
            && status.error == "Stale"
        {
            return self.failed_job(ctx, write, occupied(force));
        }
        let (cause, directory, partial) = match result {
            Ok(status) => (status.error, status.directory, status.partial),
            Err(error) => (format!("{error:?}"), String::new(), String::new()),
        };
        if !cause.is_empty() && !directory.is_empty() {
            let error = self.directory_failure(&directory, &cause);
            return self.failed_job(ctx, write, error);
        }
        if !cause.is_empty() {
            let error = self.save_error(ctx, &write, &cause)?;
            return self.failed_job(ctx, write, error);
        }
        let prose = if let (Some(_), Content::Buffer(draft)) =
            (write.target, content)
        {
            self.saved_source(ctx, draft)
        } else {
            Ok(())
        };
        self.saved_after_all(ctx, &write);
        let made = write.made.as_deref().unwrap_or(&directory);
        self.written(made, &partial, write.theirs);
        let mut reported = self.publish_message(ctx);
        if let Err(error) = prose {
            self.fails(&format!("Applying prose options: {error:?}"));
            let diagnostic = self.publish_message(ctx);
            reported = reported.and(diagnostic);
        } else if let Some(refusal) = write.refusal {
            self.says(refusal);
        }
        self.view_landed(write.draft());
        let viewed = self.view_saved(ctx);
        self.written_after_all(ctx, &write);
        let discarded = self.discard_settled(ctx, &write);
        self.continue_save(ctx, write).and(discarded).and(viewed).and(reported)
    }

    /// Drop the changes that a forced quit gave up during this write.
    fn discard_settled(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
    ) -> Result<(), Error> {
        let (Some(draft), Some(given)) = (write.draft(), write.given) else {
            return Ok(());
        };
        if given != super::changes(ctx, draft)?.head {
            return Ok(());
        }
        self.abandon(ctx, draft)
    }

    fn written(&self, directory: &str, partial: &str, theirs: bool) {
        // A later ordinary write in :wa must not hide the directory.
        let mut state = self.save_state.borrow_mut();
        let path = if directory.is_empty() {
            state.directory.clone()
        } else {
            format!("{}/", self.directory_name(directory))
        };
        if state.directory.is_empty() {
            state.directory.clone_from(&path);
        }
        drop(state);
        let mut message = String::from("written");
        if theirs {
            message.push_str(", with another Client's changes");
        }
        if !path.is_empty() {
            let _ = write!(message, "; made directory {path}");
        }
        if !partial.is_empty() {
            let _ = write!(
                message,
                " (could not remove an earlier partial copy {partial})"
            );
        }
        self.says(&message);
    }

    fn failed_job(
        &self,
        ctx: &dyn Calls,
        mut write: Writing,
        error: String,
    ) -> Result<(), Error> {
        let name = self.write_name(ctx, &write);
        self.failed(ctx, &write, error.clone());
        if write.let_go {
            self.left_unwritten([(name, None)]);
        } else {
            self.not_written(ctx, name, None)?;
        }
        self.fails(&error);
        if let Some(batch) = write.batch.as_mut() {
            batch.lost = true;
            batch.refused(self, ctx, error)?;
            return self.continue_save(ctx, write);
        }
        self.publish_message(ctx)?;
        self.save_finished(ctx, error)
    }

    fn continue_save(
        &self,
        ctx: &dyn Calls,
        write: Writing,
    ) -> Result<(), Error> {
        let continued =
            write.batch.map_or(Ok(true), |batch| advance(self, ctx, batch));
        match continued {
            Ok(true) => {}
            Ok(false) => {
                self.vim.borrow_mut().unpicked();
                return self.publish_message(ctx);
            }
            Err(error) => {
                self.vim.borrow_mut().unpicked();
                self.save_finished(ctx, format!("{error:?}"))?;
                return Err(error);
            }
        }
        if let Some(next) = self.writing.borrow_mut().as_mut() {
            next.quit = write.quit;
            next.global = write.global;
            next.refusal = write.refusal;
            next.theirs |= write.theirs;
            return Ok(());
        }
        if let Some(how) = write.quit {
            let finished = self.save_finished(ctx, String::new());
            return self.finish_quit(ctx, how).and(finished);
        }
        if write.global
            && let Err(error) = self.global_lines(ctx, false)
        {
            self.save_finished(ctx, format!("{error:?}"))?;
            return Err(error);
        }
        if self.writing.borrow().is_none()
            && self.save_state.borrow().phase == "running"
        {
            self.save_finished(ctx, String::new())?;
        }
        Ok(())
    }

    fn saved_source(&self, ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        if !self.draft_names.borrow().contains_key(&draft) {
            return Ok(());
        }
        let Some(target) = super::draft_source(ctx, draft)? else {
            return Ok(());
        };
        self.draft_names.borrow_mut().remove(&draft);
        self.vim.borrow_mut().sourced(draft, target);
        let prose = self.file_prose(ctx, draft, target)?;
        for stay in self.stays.borrow().values().filter(|s| s.draft == draft) {
            self.vim.borrow_mut().window_prose(stay.window, prose)?;
            self.publish_window_options(ctx, stay)?;
        }
        Ok(())
    }

    fn save_capacity(&self) -> Result<(), Error> {
        let state = self.save_state.borrow();
        if state.phase != "running" && state.sequence == u64::MAX {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn save_started(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut state = self.save_state.borrow_mut();
        if state.phase == "running" {
            return Ok(());
        }
        state.sequence = state.sequence.checked_add(1).ok_or(Error::NoSpace)?;
        state.phase = "running".into();
        state.directory.clear();
        state.error.clear();
        drop(state);
        let stay = self.stay()?;
        self.publish_fact(ctx, &stay, stay.cells.saving).map(|_| ())
    }

    fn save_finished(
        &self,
        ctx: &dyn Calls,
        mut error: String,
    ) -> Result<(), Error> {
        if !error.is_empty() {
            // The text is not on disk, so no quit may leave it behind.
            self.held_quit.set(None);
        }
        let phase = if error.is_empty() { "done" } else { "failed" };
        let mut end = error.len().min(4096);
        while !error.is_char_boundary(end) {
            end -= 1;
        }
        error.truncate(end);
        let mut state = self.save_state.borrow_mut();
        if state.phase == phase && state.error == error {
            return Ok(());
        }
        state.phase = phase.into();
        state.error = error;
        drop(state);
        let stay = self.stay()?;
        self.publish_fact(ctx, &stay, stay.cells.saving).map(|_| ())
    }

    pub(super) fn finish_quit(
        &self,
        ctx: &dyn Calls,
        how: Quit,
    ) -> Result<(), Error> {
        self.vim.borrow_mut().unpicked();
        if self.unsaved(ctx)? {
            self.fails(E37);
            self.publish_message(ctx)?;
            return Ok(());
        }
        if how == Quit::Write && self.close_split(ctx, false)? {
            return Ok(());
        }
        if !self.guard_end(ctx, how)? {
            self.ended(ctx, how)?;
        }
        Ok(())
    }
}

/// The line for a refused write, from what the write recorded when it
/// started.
fn file_error(named: &Named, cause: &str) -> String {
    use reovim_fs_api::{MODE_CHANGED, PART_WRITTEN};
    use reovim_text_api::{SOURCE_CHANGED, SOURCE_READ_ONLY};
    if let Some(dir) = cause.strip_prefix(reovim_fs_api::NO_TEMPORARY) {
        return format!("{E212}: Cannot create a temporary file in {dir}");
    }
    if let Some(line) = pinned_refusal(cause) {
        return line;
    }
    let changed = cause.strip_prefix(MODE_CHANGED);
    if let Some(copy) = changed.or_else(|| cause.strip_prefix(PART_WRITTEN)) {
        let name = named.absolute.as_deref().unwrap_or("File");
        return recovery(name, changed.is_some(), copy);
    }
    if cause == "Unsupported" {
        return format!("{E212}: Streamed save requires atomic replacement");
    }
    if !matches!(cause, SOURCE_CHANGED | SOURCE_READ_ONLY | store::IS_DIRECTORY)
    {
        return format!("{E212}: {cause}");
    }
    let name =
        named.relative.as_ref().map_or(String::new(), |s| format!("\"{s}\" "));
    match cause {
        SOURCE_CHANGED => format!("{name}{CHANGED}"),
        SOURCE_READ_ONLY => {
            format!("E505: {name}is read-only (add ! to override)")
        }
        _ if name.is_empty() => String::from("E502: Is a directory"),
        _ => format!("E502: {name}is a directory"),
    }
}

fn pinned_refusal(cause: &str) -> Option<String> {
    use reovim_fs_api::{KEEP_GROUP, KEEP_MODE, KEEP_OWNER, OTHER_NAMES};
    let reason = match cause {
        KEEP_OWNER => String::from("Cannot keep the file's owner"),
        KEEP_GROUP => String::from("Cannot keep the file's group"),
        KEEP_MODE => String::from("Cannot keep the file's mode"),
        _ => {
            let name = cause.strip_prefix(OTHER_NAMES)?;
            format!(
                "{name} has other names and is too large to be written \
                 over in place"
            )
        }
    };
    Some(format!(
        "{E212}: {reason}. Use :w OTHERNAME to save under another name"
    ))
}

fn recovery(name: &str, mode_changed: bool, copy: &str) -> String {
    let issue = if mode_changed {
        format!("the mode of {name} changed")
    } else {
        format!("{name} is part written")
    };
    if copy.is_empty() {
        return format!("{E212}: {issue}");
    }
    format!("{E212}: {issue}; the whole text is in {copy}")
}

fn occupied(force: bool) -> String {
    if force { format!("{E212}: Gone") } else { super::E13.into() }
}

fn status(
    ctx: &dyn Calls,
    held: Handle,
    content: Content,
) -> Result<store::Status, Error> {
    let bytes = ops::read(ctx, held, 0, SAVE_STATUS_BYTES)?;
    match content {
        Content::Bytes(_) | Content::New(_) => decode(&bytes),
        Content::Buffer(_) | Content::Partial => {
            let status: publish::Status = decode(&bytes)?;
            Ok(store::Status {
                done: status.done,
                error: status.error,
                directory: status.directory,
                partial: status.partial,
            })
        }
    }
}

impl reovim_client_api::saving::Api for Editor {
    fn state(
        &self,
        _: &dyn Calls,
        rd: Rd,
    ) -> Result<reovim_client_api::saving::State, Error> {
        if self.read_context(rd)?.1.saving != rd {
            return Err(Error::Unsupported);
        }
        Ok(self.save_state.borrow().clone())
    }
}
