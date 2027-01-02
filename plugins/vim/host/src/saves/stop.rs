//! Typed keys wait for a save to end. A typed Ctrl-C ends the wait, and
//! a save that is refused or fails drops the keys behind it.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::keyboard::Press;
use reovim_client_api::{one_line, width};
use reovim_plugin_vim::keyed;
use reovim_sdk::walk::ROOT;
use reovim_text_api::SAVE_CANCELLED;

use super::{
    Batch, Calls, Content, E212, Editor, Error, Rd, Rights, Writing, ops,
};
use crate::{Input, Key, Mode, NONE, TYPED};

/// What the row says until Esc.
const DROPPED: &str = "Refused, keys are dropped until Esc";
/// What the names of the files that were not saved stand behind.
const UNWRITTEN: &str = "not written: ";
/// Why an ask that a person waited for is refused.
pub const SILENT: &str = "the server does not answer";

const UNFINISHED: &str = "The last save is still finishing";

/// The longest file name the row shows whole, in cells with its quotes.
const NAME: usize = 26;
/// The room for several names beside [`UNWRITTEN`] and [`SILENT`].
const NAMES: usize = 39;

/// A draft and its newest change.
pub(super) type Whole = (Rd, u64);

#[derive(Default)]
pub struct Unwritten {
    /// The files on the row, until the next key. With each the text that
    /// was refused, if it was to go whole into its own file.
    names: Vec<(String, Option<Whole>)>,
    /// Keys behind a refusal were dropped, so no key runs until Esc.
    waits: bool,
    /// Typed keys have run since the server took the last edit.
    behind: bool,
    /// Failed saves whose file has not landed since: the file, how the
    /// person knows it, and the error.
    failed: Vec<(String, String, String)>,
    /// Saves whose answer the lost link took with it.
    pub unsure: Vec<String>,
    /// The changed files of a `:wa` that it has not come to yet. They
    /// are named beforehand: a server that is gone tells no name.
    pub asked: Vec<(Rd, String)>,
    /// A Ctrl-C stopped that `:wa`. The row named the files, and only a
    /// lost server names them again.
    pub stopped: bool,
    /// By draft, where it was when W12 told of an edit elsewhere, and
    /// that edit.
    pub elsewhere: BTreeMap<Rd, (u64, u64)>,
    /// The view whose window did not close, as W12 of it says.
    pub closing: Option<Rd>,
    /// The windows asked for so far, of those that close together.
    pub group: Vec<Rd>,
    /// By draft, the edit elsewhere that `keep` put the text over. It goes
    /// once `u` shows that edit or a save has said what it wrote over.
    pub kept: BTreeMap<Rd, u64>,
    /// The row of a save that wrote such text, until a person can have read it.
    pub over: super::landed::Unread,
    /// The version on the disk that a row told of, by file.
    pub told: BTreeMap<Rd, u64>,
    /// The directory and name of a new file that the server may have made.
    pub made: Option<(Rd, String)>,
}

impl Editor {
    /// What the row says while a save runs, or keys or a quit wait for it.
    /// The second line is which files a save left unwritten: a message
    /// that has no room beside them goes first, as it says why.
    pub(crate) fn save_word(&self) -> Option<Vec<u8>> {
        let left = self.unwritten.borrow();
        // The notice names them all where the server did not answer.
        let said = self.message();
        let told = said.starts_with(UNWRITTEN) && said.ends_with(SILENT);
        let names = left.names.iter().filter(|_| !told);
        let names: Vec<_> = names.map(|(name, _)| cut(name)).collect();
        let word = format!("{UNWRITTEN}{}", names.join(", "));
        let word = (!names.is_empty()).then(|| format!("\n{word}"));
        if left.waits {
            let word = word.unwrap_or_default();
            return Some(format!("{DROPPED}{word}").into_bytes());
        }
        let word = word.map(String::into_bytes);
        if word.is_some() && !self.save_awaited() {
            return word;
        }
        self.save_wait_word().or(word)
    }

    /// Let the bar say `writing` once the message has gone.
    pub(super) fn outlast_notice(&self, ctx: &dyn Calls) {
        if let Some(write) = self.writing.borrow_mut().as_mut()
            && let Some(until) = write.notice
            && crate::clock_now(ctx).is_ok_and(|now| now >= until)
        {
            write.notice = None;
        }
    }

    fn save_wait_word(&self) -> Option<Vec<u8>> {
        let queued = self.queue.borrow().len();
        let any = queued != 0
            || self.held_quit.get().is_some()
            || self.leaving.get().is_some();
        if !any || !self.save_waiting() {
            let writing = self.writing.borrow();
            let bar =
                writing.as_ref().is_some_and(|write| write.notice.is_none());
            return bar.then(|| b"writing".to_vec());
        }
        let word = if queued == 0 {
            String::from("waiting for write, Ctrl-C stops it")
        } else {
            format!("waiting for write ({queued} queued), Ctrl-C stops it")
        };
        Some(word.into_bytes())
    }

    /// Stop the running save at a typed Ctrl-C, with every key before
    /// it and all the save had left to do. A write that can no longer
    /// be cancelled ends by itself and reports its result then.
    pub(crate) fn stop_save(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let cut = self.queue.borrow().iter().position(|input| {
            input.origin == TYPED && input.press.key == Key::Ctrl('c').code()
        });
        let Some(cut) = cut else { return Ok(()) };
        if self.leaving.take().is_some() {
            return self.stop_leaving(ctx, cut);
        }
        if self.stop_page(ctx)? {
            return self.drop_wait(ctx, cut);
        }
        if !self.save_awaited() {
            return Ok(());
        }
        let Some(mut write) = self.writing.take() else { return Ok(()) };
        // Any refusal means the same here: the write runs on by itself.
        let cancelled = write.cancel(ctx).unwrap_or(false);
        let name = self.write_name(ctx, &write);
        let mut left = Vec::new();
        if cancelled {
            left.push(name.clone());
        }
        let batch = write.batch.take();
        self.held_quit.set(None);
        self.vim.borrow_mut().unpicked();
        self.vim.borrow_mut().unheld();
        let closed = if cancelled {
            let closed = match write.start {
                Some(_) => Ok(()),
                None => ops::close(ctx, write.held),
            };
            self.save_finished(ctx, SAVE_CANCELLED.into()).and(closed)
        } else {
            write.quit = None;
            write.global = false;
            write.let_go = true;
            write.notice = super::notice(ctx);
            self.writing.replace(Some(write));
            Ok(())
        };
        let dropped = self.drop_wait(ctx, cut);
        if let Some(batch) = batch {
            left.extend(self.not_begun(ctx, batch)?);
        }
        if !left.is_empty() {
            // The row cuts long names. `:messages` has them whole.
            let line = format!("Not written: {}", left.join(", "));
            self.messages.borrow().push(ctx, 3, &line)?;
        }
        self.left_unwritten(left.into_iter().map(|name| (name, None)));
        if cancelled {
            self.fails("Save stopped");
        } else {
            self.says(&format!("Stopped waiting, still saving {name}"));
        }
        self.publish_message(ctx).and(closed).and(dropped)
    }

    /// Every save of a Buffer that somebody asks for comes through here.
    /// One that started no write is refused. `:{range}w` is no save.
    pub(crate) fn save_asked(
        &self,
        ctx: &dyn Calls,
        path: &str,
        started: Result<bool, Error>,
    ) -> Result<bool, Error> {
        if started == Ok(true) {
            return started;
        }
        let draft = self.stay()?.draft;
        let (name, text) = match path {
            "" => (self.file_name(ctx, draft), text_now(ctx, draft)),
            path => (quoted(Some(path)), None),
        };
        if started == Err(Error::Gone) {
            self.unsure(ctx, &name);
        }
        self.not_written(ctx, name, text)?;
        let busy = matches!(started, Err(Error::Busy | Error::Cancelled))
            || self.other_waits(path);
        if self.tell_silent(ctx, busy) { Ok(false) } else { started }
    }

    /// Say of the files left unwritten that the server does not answer,
    /// where that is why. `busy` is a refusal the notice does not have.
    pub(super) fn tell_silent(&self, ctx: &dyn Calls, busy: bool) -> bool {
        let busy = busy || self.vim.borrow().notice().2.ends_with(": Busy");
        if !busy || !self.unanswered(ctx) {
            return false;
        }
        let left = self.unwritten.borrow();
        let names: Vec<_> =
            left.names.iter().map(|(name, _)| name.as_str()).collect();
        let word = unanswered(&names);
        if names.iter().any(|name| !word.contains(name)) {
            // The row cuts long names. `:messages` has them whole.
            let line = format!("Not written: {}", names.join(", "));
            let _ = self.messages.borrow().push(ctx, 3, &line);
        }
        drop(left);
        self.fails(&word);
        true
    }

    /// The server got the start of the save and says nothing. Nobody
    /// knows its end until the word comes, and nothing waits for that.
    pub(super) fn start_unheard(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let mut writing = self.writing.take().ok_or(Error::Closed)?;
        let word = unheard(&self.write_name(ctx, &writing));
        self.fails(&word);
        (writing.let_go, writing.unheard) = (true, Some(word));
        self.writing.replace(Some(writing));
        self.drop_typed(ctx)?;
        Ok(true)
    }

    /// Whether a save to another file, `path`, was refused for one that has
    /// not ended.
    fn other_waits(&self, path: &str) -> bool {
        !path.is_empty() && self.message() == UNFINISHED
    }

    /// Say that the save landed. After a late word a message that came
    /// since stays, as it is about something else.
    pub(super) fn landed(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
        message: &str,
    ) {
        let said = self.message();
        let old = ["", UNFINISHED].contains(&said.as_str());
        if write.unheard.as_ref().is_some_and(|word| !old && said != *word) {
            let _ = self.messages.borrow().push(ctx, 6, message);
            return;
        }
        self.says(message);
    }

    /// `:{range}w PATH` is no save and keeps no name. It is named here
    /// where the server does not answer, and what was typed behind it goes.
    pub(crate) fn tell_silent_lines(
        &self,
        ctx: &dyn Calls,
        path: &str,
        tried: Result<(), Error>,
    ) -> Result<(), Error> {
        let name = match path {
            "" => self.file_name(ctx, self.stay()?.draft),
            path => quoted(Some(path)),
        };
        // Some of its asks say so in the row, others with the error.
        let gave_up = tried == Err(Error::Busy);
        let busy = gave_up || self.vim.borrow().notice().2.ends_with(": Busy");
        let silent = (busy || self.other_waits(path)) && self.unanswered(ctx);
        if silent {
            self.fails(&unanswered(&[&name]));
        }
        // It may answer again by now, and the lines are still not written.
        if busy || silent {
            self.drop_typed(ctx)?;
        }
        if gave_up && silent { Ok(()) } else { tried }
    }

    /// Why an ask failed, in the words of the row.
    pub(crate) fn why_failed(&self, ctx: &dyn Calls, error: Error) -> String {
        match error {
            Error::Busy if self.unanswered(ctx) => String::from(SILENT),
            Error::Cancelled if self.commanded.attached() => {
                format!("{SILENT}, this may be done all the same")
            }
            error => format!("{error:?}"),
        }
    }

    /// Whether the server says nothing now. Opening a directory is
    /// `Busy` for no other reason in an attached editor. In any other the
    /// link may be taken for a moment, and nothing is silent.
    pub(crate) fn unanswered(&self, ctx: &dyn Calls) -> bool {
        if !self.commanded.attached() {
            return false;
        }
        let root = self.root.get().unwrap_or(ROOT);
        match ctx.open(root, Rights::READ) {
            Ok(h) => ops::close(ctx, h) == Err(Error::Busy),
            Err(error) => error == Error::Busy,
        }
    }

    /// A save was refused, or it failed, or an edit had no room: name
    /// the file that does not have the text and drop the keys behind.
    pub(crate) fn not_written(
        &self,
        ctx: &dyn Calls,
        name: String,
        text: Option<Whole>,
    ) -> Result<(), Error> {
        // Any other reason is an answer, so the link is there.
        if self.message().starts_with(E212) {
            self.unsure(ctx, &name);
        }
        self.left_unwritten([(name, text)]);
        self.drop_typed(ctx)
    }

    /// Drop the keys behind a refusal: they were typed for what is not
    /// there, and a quit among them would lose it.
    pub(crate) fn drop_typed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.held_quit.set(None);
        self.vim.borrow_mut().unpicked();
        self.save_refused.set(true);
        // Also what was typed while long work ran, which `clear_inputs` keeps.
        self.slices.carried.set(false);
        // A key can be on its way in the turn that has the refusal.
        let stay = self.stay()?;
        let late = stay.surface.region()?.take_keys(ctx)?;
        let pending = stay.keyboard_pending.get() + late.len() as u64;
        stay.keyboard_pending.set(pending);
        let typed = |input: &Input| input.origin == TYPED;
        // Those laid aside were counted then.
        let aside = core::mem::take(&mut *self.aside.borrow_mut());
        let queued = !aside.is_empty() || self.queue.borrow().iter().any(typed);
        if queued || !late.is_empty() {
            self.keys_dropped();
        }
        self.clear_inputs(ctx)?;
        if self.half_typed() { self.end_half_typed(ctx) } else { Ok(()) }
    }

    /// Keys behind a refusal were dropped, and more can follow that were
    /// typed for the same. Run no typed key until Esc or Ctrl-C.
    ///
    /// ```
    /// // The terminal has thrown away what it still held.
    /// reovim_plugin_vim_host::Editor::new().keys_dropped();
    /// ```
    pub fn keys_dropped(&self) {
        self.unwritten.borrow_mut().waits = true;
        // The next turn shows it.
        self.draining.set(true);
    }

    /// An edit was refused, and with it all that ran behind it.
    pub(crate) fn dropped_behind(&self) {
        let behind = self.unwritten.borrow().behind;
        self.edits_taken(false);
        if behind {
            self.keys_dropped();
        }
    }

    pub(crate) fn edits_taken(&self, pending: bool) {
        self.unwritten.borrow_mut().behind &= pending;
    }

    /// Whether typed keys are dropped until Esc or Ctrl-C. A click is
    /// to do nothing then either.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.takes_no_key());
    /// editor.keys_dropped();
    /// assert!(editor.takes_no_key());
    /// ```
    #[must_use]
    pub fn takes_no_key(&self) -> bool {
        self.unwritten.borrow().waits
    }

    /// Whether a refusal finds a command half typed. The rest of it is
    /// still to come, as if its beginning had been dropped.
    pub(crate) fn half_typed(&self) -> bool {
        let half = self.prompt_open.get() || self.vim.borrow().unfinished();
        if half {
            self.keys_dropped();
        }
        half
    }

    fn end_half_typed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let esc = Key::Esc.code();
        if self.vim.borrow().recording().is_some() {
            // The macro ends it too.
            self.recorded.borrow_mut().push(esc);
        }
        if self.prompt_open.get() {
            // The line is the minibuffer's, which takes the key.
            let press = Press { key: esc, when: 0, source: NONE };
            self.routed(ctx, keyed(Key::Esc, TYPED, &press))?;
            return self.perform_prompt(ctx);
        }
        let effect = self.vim.borrow_mut().end_command();
        self.act(ctx, effect)
    }

    /// `input` when it is to run. After a refusal that dropped keys no
    /// typed one is, until Esc or Ctrl-C. Those do nothing else. A key
    /// that the terminal read together with the Esc runs.
    pub(crate) fn to_run(&self, mut input: Input) -> Option<Input> {
        if input.origin != TYPED {
            self.observed(&input);
            return Some(input);
        }
        let key = Key::of(input.press.key);
        let waits = self.takes_no_key();
        if let Some(Key::Alt(next)) = key.filter(|_| waits) {
            input.press.key = Key::Char(next).code();
        } else if waits {
            let ends = matches!(key, Some(Key::Esc | Key::Ctrl('c')));
            self.unwritten.borrow_mut().waits = !ends;
            return None;
        }
        let mode = self.vim.borrow().mode();
        let inserts = matches!(mode, Mode::Insert | Mode::Replace);
        let left = &mut *self.unwritten.borrow_mut();
        left.waits = false;
        left.names.clear();
        if mode == Mode::Normal {
            left.behind = true;
        } else if inserts && key == Some(Key::Esc) {
            // The Insert begun behind the edit is over.
            left.behind = false;
        }
        self.observed(&input);
        Some(input)
    }

    /// Keep these names on the row until the next key. The notice of a
    /// later write does not replace them.
    pub(super) fn left_unwritten(
        &self,
        names: impl IntoIterator<Item = (String, Option<Whole>)>,
    ) {
        let left = &mut self.unwritten.borrow_mut().names;
        for (name, text) in names {
            // Two texts for one name: no save has both.
            let one = left.iter().all(|had| had.0 != name || had.1 == text);
            left.retain(|(other, _)| *other != name);
            left.push((name, text.filter(|_| one)));
        }
    }

    /// Keep a save that failed until its file lands or the editor has
    /// left. A write that is only refused is none, as in Neovim.
    pub(super) fn failed(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
        error: String,
    ) {
        if error.starts_with(E212) || error.starts_with("E503") {
            let (file, name) =
                (self.write_file(ctx, write), self.write_name(ctx, write));
            let failed = &mut self.unwritten.borrow_mut().failed;
            failed.retain(|(other, ..)| *other != file);
            failed.push((file, name, error));
        }
    }

    /// Whether the link is lost, and with it the word whether the save
    /// of `name` landed.
    pub(super) fn unsure(&self, ctx: &dyn Calls, name: &str) -> bool {
        let lost = gone(ctx);
        if lost {
            self.unwritten.borrow_mut().unsure.push(name.into());
        }
        lost
    }

    /// A later save of the file landed: its failure is history.
    pub(super) fn saved_after_all(&self, ctx: &dyn Calls, write: &Writing) {
        if self.unwritten.borrow().failed.is_empty() {
            return;
        }
        let file = self.write_file(ctx, write);
        let failed = &mut self.unwritten.borrow_mut().failed;
        failed.retain(|(other, ..)| *other != file);
    }

    /// A save landed after another one of its file was refused. The row
    /// names the file no longer when that text is on disk now.
    pub(super) fn written_after_all(&self, ctx: &dyn Calls, write: &Writing) {
        let Some(landed) = write.draft() else { return };
        let mut names = core::mem::take(&mut self.unwritten.borrow_mut().names);
        names.retain(|(_, text)| !self.on_disk(ctx, landed, *text));
        self.unwritten.borrow_mut().names = names;
    }

    /// Whether the save of `landed` has left `text` in its own file.
    fn on_disk(
        &self,
        ctx: &dyn Calls,
        landed: Rd,
        text: Option<Whole>,
    ) -> bool {
        let Some((draft, _)) = text else { return false };
        let file = |rd| self.mounted_file(rd).map_or(rd, |(file, _)| file);
        file(draft) == file(landed)
            && text_now(ctx, draft) == text
            && self.unsaved_draft(ctx, draft) == Ok(false)
    }

    /// A `:wa` came to this draft, or the draft was closed.
    pub(crate) fn not_left(&self, draft: Rd) {
        self.unwritten.borrow_mut().asked.retain(|(at, _)| *at != draft);
    }

    /// What to say after the editor has left: the failed saves, those
    /// that nobody knows the end of and the files not begun.
    pub(super) fn take_failed(&self, ctx: &dyn Calls) -> Option<String> {
        let mut left = core::mem::take(&mut *self.unwritten.borrow_mut());
        if left.stopped {
            left.asked = self.still_left(ctx, &left);
        }
        let failed = left
            .failed
            .iter()
            .map(|(_, name, why)| (name, one_line(why)))
            .map(|(name, why)| format!("not written: {name}: {why}"));
        let unsure = left
            .unsure
            .iter()
            .map(|name| format!("not known whether {name} was written"));
        let asked: Vec<_> =
            left.asked.iter().map(|(_, name)| name.as_str()).collect();
        let asked = (!asked.is_empty())
            .then(|| format!("not written: {}", asked.join(", ")));
        let lines: Vec<_> = failed.chain(unsure).chain(asked).collect();
        (!lines.is_empty()).then(|| lines.join("\nreovim: "))
    }

    /// The files of a stopped `:wa` to name on leaving. While the server is
    /// there the row was enough.
    fn still_left(
        &self,
        ctx: &dyn Calls,
        left: &Unwritten,
    ) -> Vec<(Rd, String)> {
        if !gone(ctx) {
            return Vec::new();
        }
        let failed = left.failed.iter().map(|(_, name, _)| name);
        let told: Vec<_> = failed.chain(&left.unsure).collect();
        let asked = left.asked.iter().filter(|(_, name)| !told.contains(&name));
        asked
            .filter(|(rd, _)| self.unsaved_draft(ctx, *rd) != Ok(false))
            .cloned()
            .collect()
    }

    /// Take the word that a save was refused or failed. What was typed
    /// before anybody could see that is to be dropped, not run.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.take_save_refused());
    /// ```
    pub fn take_save_refused(&self) -> bool {
        self.save_refused.take()
    }

    fn not_begun(
        &self,
        ctx: &dyn Calls,
        batch: Batch,
    ) -> Result<Vec<String>, Error> {
        if let Some(error) = batch.failure {
            self.fails(&error);
            self.publish_message(ctx)?;
        }
        let left = &mut *self.unwritten.borrow_mut();
        left.stopped = true;
        Ok(left.asked.iter().map(|(_, name)| name.clone()).collect())
    }

    /// Those of `drafts` that have changes, with their names.
    pub(super) fn changed_names<'a>(
        &self,
        ctx: &dyn Calls,
        drafts: impl IntoIterator<Item = &'a Rd>,
    ) -> Vec<(Rd, String)> {
        drafts
            .into_iter()
            .filter(|draft| self.is_for_all(ctx, **draft) != Ok(false))
            .map(|draft| (*draft, self.file_name(ctx, *draft)))
            .collect()
    }

    /// Whether a save has lost its answer, and so the link is gone.
    pub(super) fn link_lost(&self) -> bool {
        !self.unwritten.borrow().unsure.is_empty()
    }

    pub(super) fn write_name(
        &self,
        ctx: &dyn Calls,
        write: &Writing,
    ) -> String {
        write.draft().map_or_else(
            || quoted(write.named.relative.as_deref()),
            |draft| self.file_name(ctx, draft),
        )
    }

    /// The file of `write` from the root, one name for every spelling.
    fn write_file(&self, ctx: &dyn Calls, write: &Writing) -> String {
        let own = write.draft().and_then(|draft| {
            let file = self.mounted_file(draft).map_or(draft, |(file, _)| file);
            self.named(ctx, None, Content::Buffer(file)).absolute
        });
        own.or_else(|| write.named.absolute.clone())
            .unwrap_or_else(|| self.write_name(ctx, write))
    }

    /// The file of `draft`, or the file that a mounted view changes.
    /// Kept names answer first, so a frame asks the server nothing.
    pub(crate) fn file_name(&self, ctx: &dyn Calls, draft: Rd) -> String {
        let draft = self.mounted_file(draft).map_or(draft, |(file, _)| file);
        let kept = self.named(ctx, None, Content::Buffer(draft)).relative;
        let name =
            kept.or_else(|| self.draft_path(ctx, draft, None).ok().flatten());
        quoted(name.as_deref())
    }

    /// [`Self::file_name`] for a row that says more after it.
    pub(crate) fn short_name(&self, ctx: &dyn Calls, draft: Rd) -> String {
        cut(&self.file_name(ctx, draft))
    }

    /// Whether a save runs that nobody has stopped waiting for. A typed
    /// Ctrl-C must then reach the editor past any number of keys.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.save_awaited());
    /// ```
    #[must_use]
    pub fn save_awaited(&self) -> bool {
        self.writing.borrow().as_ref().is_some_and(|write| !write.let_go)
    }

    /// Whether a typed Ctrl-C ends a wait: for a save of this editor, or
    /// for one of another Client that its quit waits for.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert!(!editor.stops_waiting());
    /// ```
    #[must_use]
    pub fn stops_waiting(&self) -> bool {
        self.leaving.get().is_some() || self.save_awaited()
    }

    /// Refuse a save while the one before it has no result yet.
    pub(crate) fn save_unfinished(&self) -> bool {
        let running = self.writing.borrow().is_some();
        if running {
            self.fails(UNFINISHED);
        }
        running
    }
}

/// The text that a save of the whole `draft` would write.
pub(super) fn text_now(ctx: &dyn Calls, draft: Rd) -> Option<Whole> {
    let head = crate::changes(ctx, draft).ok()?.head;
    // One without a history always says 0.
    (head != 0).then_some((draft, head))
}

/// Whether the server is gone.
fn gone(ctx: &dyn Calls) -> bool {
    matches!(ops::info(ctx, ROOT), Err(Error::Gone))
}

/// The row of the files that a silent server did not take. The reason
/// stays in sight on 80 columns: the names share what it leaves.
pub(super) fn unanswered(names: &[&str]) -> String {
    let all: Vec<_> = names.iter().map(|name| cut(name)).collect();
    let all = match &all[..] {
        [first, more @ ..]
            if !more.is_empty() && cells(&all.join(", ")) > NAMES =>
        {
            format!("{first} and {} more", more.len())
        }
        all => all.join(", "),
    };
    format!("{UNWRITTEN}{all}: {SILENT}")
}

/// The row of a save whose end nobody knows, as wide at most.
pub(super) fn unheard(name: &str) -> String {
    format!("not known if {} was written: {SILENT}", cut(name))
}

fn quoted(name: Option<&str>) -> String {
    let Some(name) = name else { return String::from("[No Name]") };
    format!("\"{}\"", one_line(name))
}

/// The end of a long name says more than its start.
pub(super) fn cut(name: &str) -> String {
    if cells(name) <= NAME {
        return name.into();
    }
    let mut room = NAME - 2;
    let fits = |&(_, letter): &(usize, char)| {
        let left = room.checked_sub(width(letter));
        room = left.unwrap_or(0);
        left.is_some()
    };
    let end = name.char_indices().rev().take_while(fits).last();
    format!("\"…{}", end.map_or("", |(at, _)| &name[at..]))
}

/// What `text` takes on the screen, where a wide letter has two cells.
fn cells(text: &str) -> usize {
    text.chars().map(width).sum()
}
