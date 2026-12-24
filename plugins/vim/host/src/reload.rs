//! File commands use the draft's guarded source refresh.

use super::{
    Calls, E37, Editor, Error, Handle, Mode, Rd, Rights, STALE, String,
    draft_source, ops, peers, write_targets::no_file,
};
use alloc::{format, string::ToString};
use core::fmt::Write as _;
use reovim_client_api::{draft, one_line, outside};
use reovim_sdk::decode;
use reovim_text_api::{bytes, history, recovery, refresh, text};

const PENDING: &str = "Cannot discard while a flush or save is pending";

impl Editor {
    /// Whether no edit is open that a flush would cut in two.
    pub(crate) fn between_edits(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let warned = self.warned(ctx)?;
        let state = self.vim.borrow().state();
        let insert =
            matches!(Mode::of(state.mode), Mode::Insert | Mode::Replace);
        Ok(!insert && !warned && self.nothing_waits())
    }

    /// Whether the engine waits for no answer: a search, a tree, a put,
    /// a pair or a step of the history.
    pub(super) fn nothing_waits(&self) -> bool {
        self.vim.borrow().state().waiting == 0
            && self.pair_pending.get().is_none()
            && self.history.borrow().is_none()
    }

    pub(crate) fn frame_flush(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.stale(ctx, Some(super::EDIT), |ctx| self.sync(ctx))?;
        // No key was at work, so the next macro or repeat still runs.
        self.vim.borrow_mut().rung();
        Ok(())
    }

    /// Take the warning to log after leaving the terminal frame.
    ///
    /// ```
    /// let editor = reovim_plugin_vim_host::Editor::new();
    /// assert_eq!(editor.take_exit_warning(), None);
    /// ```
    pub fn take_exit_warning(&self) -> Option<String> {
        self.exit_warning
            .take()
            .map(|names| format!("Changes to {names} may remain on the server"))
    }

    fn pending_discard(mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        let h = ctx.open(rd, Rights::READ)?;
        let status = draft::Call(&mut ctx, h).status();
        ops::close(ctx, h)?;
        let status = status?;
        Ok(status.pending || status.uncertain)
    }

    pub(super) fn discard_busy(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        let busy = self.save_awaited()
            || self.installing() == Some(rd)
            || Self::pending_discard(ctx, rd)?;
        if busy {
            self.fails(PENDING);
        }
        Ok(busy)
    }

    pub(super) fn quit_pending(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let rd = self.stay()?.draft;
        if !Self::pending_discard(ctx, rd)? {
            return Ok(false);
        }
        let held = |draft| self.draft_names.borrow().contains_key(&draft);
        if self.current_directory().is_some()
            || !self.windows_call(ctx, |call| {
                super::window_commands::last_window(ctx, call)
            })?
            || self.repl_guard_origin(ctx, rd, false)?
            || self.other_unsaved(ctx, |draft| draft == rd, held)?.is_some()
        {
            self.fails(PENDING);
        } else {
            self.warn_pending(rd);
            self.ended(ctx, super::Quit::Force)?;
        }
        Ok(true)
    }

    fn warn_pending(&self, rd: Rd) {
        let draft = self.mounted_file(rd).map_or(rd, |(original, _)| original);
        let names = self.file_names.borrow();
        let intended = self.draft_names.borrow();
        let name = names
            .get(&draft)
            .or_else(|| intended.get(&draft))
            .map_or("[No Name]", String::as_str);
        let mut warning = self.exit_warning.borrow_mut();
        let list = warning.get_or_insert_with(String::new);
        if !list.is_empty() {
            list.push_str(", ");
        }
        let _ = write!(list, "\"{}\"", one_line(name));
    }

    pub(super) fn discard_at_exit(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        match self.discard_file(ctx, rd) {
            Err(Error::Busy) => {
                self.warn_pending(rd);
                Ok(())
            }
            result => result,
        }
    }

    pub(super) fn discard_all(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let list =
            reovim_sdk::cell::resolve(ctx, super::ROOT, "/self/dev/buffers")?;
        for rd in ops::children(ctx, list)? {
            self.discard_listed(ctx, rd)?;
        }
        self.ended(ctx, super::Quit::All(true))
    }

    fn discard_listed(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if !super::bufferlist::listed(ctx, rd)?
            || super::draft_source(ctx, rd)?.is_none()
        {
            return Ok(());
        }
        if Self::pending_discard(ctx, rd)? {
            self.warn_pending(rd);
        } else if self.unsaved_here(ctx, rd)? {
            self.discard_at_exit(ctx, rd)?;
        }
        Ok(())
    }

    pub(super) fn discard_modified(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        if super::peers::own_edits(ctx, rd)? {
            self.discard_file(ctx, rd)?;
        }
        Ok(())
    }

    pub(super) fn discard_file(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let (mounted, shown) = (self.mounted_file(rd), rd);
        let rd = mounted.as_ref().map_or(rd, |(original, _)| *original);
        let Some(source) = super::draft_source(ctx, rd)? else {
            return Ok(());
        };
        if !ops::info(ctx, rd)?.apis.contains(&outside::hash()) {
            return Ok(());
        }
        super::refused::forget_shown(ctx, shown)?;
        let h = ctx.open(rd, Rights::WRITE)?;
        let mut file = outside::Call(&mut ctx, h);
        let result = match mounted {
            Some((_, mount)) => file.abandon_view(mount),
            None => file.abandon(),
        };
        ops::close(ctx, h)?;
        if result == Err(Error::Stale) {
            let root =
                ops::where_is(ctx, self.root.get().unwrap_or(super::ROOT))?;
            let path = self.listed_path(ctx, &root, source)?;
            let path = one_line(&path);
            let message = format!("\"{path}\" kept: changed by another client");
            // Warnings in the shared log also reach every peer's row.
            super::logged(ctx, 5, &message)?;
            self.says(&message);
            return Ok(());
        }
        result
    }

    pub(super) fn checktime(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let listing = self.check_listing(ctx);
        let mut report = Report::default();
        for item in self.listed(ctx)? {
            let path = self.draft_path(ctx, item.draft, Some(item.source))?;
            let checked = self.check_file(ctx, item.draft, true);
            let place = match checked {
                Ok(Checked::Current) => None,
                _ => in_place(ctx, item.source)?,
            };
            let path = path.unwrap_or_default();
            report.record((&path, item.draft), &checked, place);
        }
        // Without its words on the row nothing was told.
        let listing = listing?;
        if let Some(draft) = report.told {
            let _ = self.tells(ctx, draft);
            self.told_now(ctx, draft);
        }
        let message = report.warning.unwrap_or(report.message);
        match listing {
            Some(error) if message.is_empty() => Ok(error),
            Some(error) => Ok(format!("{error}; {message}")),
            None => Ok(message),
        }
    }

    /// Bring the draft of a file about to be shown up to date. A file
    /// opened by name also looks at the disk; a retained draft does not.
    pub(super) fn reopen_file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        disk: bool,
        place: Place,
    ) -> Result<(), Error> {
        let Some(source) = draft_source(ctx, rd)? else { return Ok(()) };
        let look = || self.check_file(ctx, rd, disk);
        match self.with_room(ctx, source, look) {
            Ok(Checked::Kept) => self.greet_stale(ctx, rd, place),
            // A save under way is no reason to leave the file unseen.
            Ok(_)
            | Err(Error::Stale | Error::Gone | Error::Denied | Error::Busy) => {
                Ok(())
            }
            Err(_) if in_place(ctx, source)?.is_some() => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// W12 for a file about to be shown. What a window beside the active
    /// one says is the output of the command that opened it; the active
    /// one is shown after its command, so its word is published here.
    fn greet_stale(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        place: Place,
    ) -> Result<(), Error> {
        if self.greeting.borrow().is_some() {
            return Ok(());
        }
        // `:e!` typed now would be for another file.
        let elsewhere = self.passing.get() || matches!(place, Place::Other);
        let warning = if elsewhere {
            let source = super::draft_source(ctx, rd)?;
            let name = self.draft_path(ctx, rd, source)?.unwrap_or_default();
            format!("W12: \"{name}\" changed in another Client, mine kept")
        } else {
            self.stale_warning(ctx, rd, true)?
        };
        if matches!(place, Place::Active) {
            self.publish_notice(ctx, 3, &warning)?;
        }
        self.greeting.replace(Some(warning));
        self.told_behind(ctx, rd);
        Ok(())
    }

    fn check_file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        disk: bool,
    ) -> Result<Checked, Error> {
        let apis = ops::info(ctx, rd)?.apis;
        let disk = disk && apis.contains(&outside::hash());
        let h = ctx.open(rd, Rights::READ | Rights::WRITE)?;
        let moved = if apis.contains(&history::hash()) {
            moved(ctx, rd, h)
        } else {
            Ok(Moved::No)
        };
        let result =
            moved.and_then(|moved| self.check_open(ctx, rd, h, moved, disk));
        ops::close(ctx, h)?;
        result
    }

    /// Load the draft again where the Buffer, or with `disk` the file,
    /// has moved on. A draft with edits of its own keeps them.
    fn check_open(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
        moved: Moved,
        disk: bool,
    ) -> Result<Checked, Error> {
        let behind = moved == Moved::On;
        // Their text is in the Buffer, whatever its save has come to.
        if behind && peers::mine(ctx, h)? {
            return Ok(Checked::Kept);
        }
        // Old bytes that are gone cannot be shown: the file is loaded, but
        // only by a look at the disk. Without one the draft moves on.
        let gone = disk && self.lost(ctx, rd)? && saved(ctx, rd)?;
        if moved != Moved::No && !gone {
            draft::Call(&mut ctx, h).adopt()?;
            self.redrawn(ctx, rd)?;
        }
        let changed = disk && outside::Call(&mut ctx, h).changed()?;
        if changed && dirty(ctx, h)? {
            return Err(Error::Stale);
        }
        if changed {
            match self.refresh_file(ctx, rd, h, false) {
                // A file read from the disk by pages has no refresh.
                Err(Error::Unsupported) => self.load_large(ctx, rd, h)?,
                other => other?,
            }
            return Ok(Checked::Loaded("on disk"));
        }
        Ok(if behind {
            Checked::Loaded("in another Client")
        } else {
            Checked::Current
        })
    }

    fn stale_warning(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        here: bool,
    ) -> Result<String, Error> {
        if self.lost(ctx, draft)? {
            return self.lost_line(ctx, draft, here);
        }
        let advice = match self.mounted_file(draft) {
            // An edit of the view's own cannot be kept, and is not lost
            // without a word.
            Some((file, _)) if super::theirs::unsent(ctx, file, draft) => {
                super::saves::NOT_MINE
            }
            Some(_) => ":e! takes theirs",
            None => super::saves::advice(ctx, draft)?,
        };
        let disk = if super::upstream::disk_moved(ctx, draft)? {
            " and on disk"
        } else {
            ""
        };
        let name = if here {
            String::new()
        } else {
            format!(": {}", self.file_name(ctx, draft))
        };
        // Last: a warning that failed told of nothing.
        self.told_behind(ctx, draft);
        Ok(format!("W12: changed in another Client{disk}. {advice}{name}"))
    }

    pub(super) fn edit_current(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        match self.edit_past(ctx, bang) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                let source = draft_source(ctx, stay.draft)?;
                return self.edit_failed(ctx, source, Err(error));
            }
        }
        if let Some((original, view)) = self.mounted_file(stay.draft) {
            let result = self.edit_view(ctx, bang, original, &view);
            return self.edit_failed(ctx, Some(view.source), result);
        }
        let external =
            ops::info(ctx, stay.draft)?.apis.contains(&outside::hash());
        let source = self.vim.borrow().source();
        let Some(file) = source.filter(|_| external) else {
            return self.reload(ctx, bang);
        };
        // Reading a lost file again answers with the same refusal.
        if !bang && self.refused(ctx)? && !self.lost(ctx, stay.draft)? {
            return self.reload(ctx, false);
        }
        let modified = peers::mine(ctx, stay.h)?;
        if modified && !bang {
            self.fails(E37);
            return Ok(());
        }
        let again = || self.take_file(ctx, stay.draft, stay.h);
        let mut result = self.with_room(ctx, file, again);
        // A file read from the disk in pages has no refresh of its own.
        let paged = result == Err(Error::Unsupported);
        if paged || bang && result == Err(Error::Stale) {
            result = self.load_shared(ctx, stay.draft, file);
        } else if bang && result.is_ok() && self.refused(ctx)? {
            // The shared text came back to this one: only the mark is left.
            result = self.reload(ctx, true);
        }
        self.edit_failed(ctx, Some(file), result)
    }

    /// The file is loaded over the shared text, whatever this window
    /// shows. Old bytes that are gone leave no text to show before.
    fn load_shared(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        source: Rd,
    ) -> Result<(), Error> {
        let buffer = peers::over(ctx, draft)?;
        let lost = source_lost(ctx, buffer)?;
        if !lost {
            self.reload(ctx, true)?;
        }
        let head = (!lost).then_some(self.handle()?);
        let file = (buffer, source);
        self.with_room(ctx, source, || load_source(ctx, file, head))?;
        self.reload(ctx, true)
    }

    /// Whether the draft refused an edit, or refuses any, as the shared
    /// text went on without it. A reload or `:w!` ends that.
    pub(super) fn refused(&self, mut ctx: &dyn Calls) -> Result<bool, Error> {
        let status = draft::Call(&mut ctx, self.handle()?).status()?;
        Ok(status.error == STALE)
    }

    /// Whether W12 stands for what the draft refuses now.
    pub(super) fn warned(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let warned = self.stay()?.warned.get() && self.refused(ctx)?;
        self.stay()?.warned.set(warned);
        Ok(warned)
    }

    /// Bring a draft up to date. The edits made here are given up.
    fn take_file(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
    ) -> Result<(), Error> {
        if super::refused::forget(ctx, h)? {
            self.redrawn(ctx, rd)?;
        }
        if peers::mine(ctx, h)? {
            return self.refresh_file(ctx, rd, h, true);
        }
        self.check_file(ctx, rd, true).map(drop)
    }

    fn edit_failed(
        &self,
        ctx: &dyn Calls,
        source: Option<Rd>,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        let Err(error) = result else { return Ok(()) };
        if let Some(source) = source
            && replaced(ctx, source)?
        {
            let name = self.where_source(ctx, true, Some(source), None)?;
            let name = name.unwrap_or_default();
            self.fails(&format!("E502: \"{name}\" is a directory"));
            return Ok(());
        }
        if let Some(source) = source
            && reovim_text_api::special(ctx, source)
        {
            self.fails(&no_file(&self.path_name(ctx, source)));
            return Ok(());
        }
        if source_error(error).is_none() {
            return Err(error);
        }
        let name =
            self.where_source(ctx, true, source, None)?.unwrap_or_default();
        self.fails(&file_failure(&name, error));
        Ok(())
    }

    fn edit_refused(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        modified: bool,
    ) -> Result<bool, Error> {
        if modified {
            self.fails(E37);
            return Ok(true);
        }
        self.discard_busy(ctx, draft)
    }

    /// Load the file under a mounted view again. The ordinary draft reads
    /// the shared Buffer back when the view closes.
    fn edit_view(
        &self,
        mut ctx: &dyn Calls,
        bang: bool,
        original: Rd,
        view: &outside::Mount,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        let mut modified = peers::mine(ctx, stay.h)?;
        // The draft answers here; only then is the Kernel asked.
        let refused = self.refused(ctx)?;
        if !refused && self.edit_refused(ctx, stay.draft, modified && !bang)? {
            return Ok(());
        }
        let stale = refused || bang && behind(ctx, view.buffer, stay.h, true)?;
        let lost = source_lost(ctx, view.buffer)?;
        if stale && !lost {
            self.reload(ctx, bang)?;
            modified = dirty(ctx, stay.h)?;
        }
        if stale && self.edit_refused(ctx, stay.draft, modified && !bang)? {
            return Ok(());
        }
        let h = ctx.open(original, Rights::READ)?;
        let changed = outside::Call(&mut ctx, h).changed();
        ops::close(ctx, h)?;
        let changed = changed?;
        // Another Client may have saved since.
        let clean = !modified && !lost;
        if clean {
            self.reload(ctx, true)?;
        }
        if clean && !changed {
            return Ok(());
        }
        if changed || lost || stale {
            // Old bytes that cannot be read leave no text to compare, so
            // the file is loaded over whatever head the Buffer has now.
            let head = (!lost).then_some(stay.h);
            let file = (view.buffer, view.source);
            self.with_room(ctx, file.1, || load_source(ctx, file, head))?;
        } else {
            self.discard_file(ctx, stay.draft)?;
        }
        self.reload(ctx, true)
    }

    pub(super) fn warn_stale(
        &self,
        ctx: &dyn Calls,
        other: Option<Rd>,
    ) -> Result<(), Error> {
        let closing = self.unwritten.borrow_mut().closing.take();
        let current = self.stay()?.draft;
        let closing = closing.filter(|draft| *draft != current);
        let other = other.or(closing);
        if other.is_none() && self.caught_up(ctx)? {
            return Ok(());
        }
        let line = self.stale_line(ctx, other)?;
        self.fails(&line);
        if other.is_none() {
            self.stay()?.warned.set(true);
        }
        Ok(())
    }

    pub(super) fn stale_line(
        &self,
        ctx: &dyn Calls,
        other: Option<Rd>,
    ) -> Result<String, Error> {
        let shown = self.stay()?.draft;
        let draft = other.unwrap_or(shown);
        self.stale_warning(ctx, draft, draft == shown)
    }

    /// [`source_lost`] for the file of `draft`, or below its view.
    pub(super) fn lost(&self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        let buffer = match self.mounted_file(rd) {
            Some((_, view)) => view.buffer,
            // A text is all here, so the Server need not be asked.
            None if ops::info(ctx, rd)?.apis.contains(&text::hash()) => {
                return Ok(false);
            }
            None => peers::over(ctx, rd)?,
        };
        source_lost(ctx, buffer)
    }

    /// The bytes around the edits are gone, so neither `!` nor another
    /// name saves them. The name is last: the row can cut a long one.
    fn lost_line(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        here: bool,
    ) -> Result<String, Error> {
        let file = self.mounted_file(draft).map_or(draft, |(file, _)| file);
        let source = super::draft_source(ctx, file)?;
        let name =
            self.where_source(ctx, true, source, None)?.unwrap_or_default();
        let place = if here { "" } else { " in its window" };
        Ok(if self.unsaved_draft(ctx, draft)? {
            format!(
                "W12: changed on disk, edits cannot be saved. \
                 :e!{place} drops them: \"{name}\""
            )
        } else {
            format!("W12: changed on disk. :e!{place} loads it: \"{name}\"")
        })
    }

    /// Say why where the file is lost or the text is behind; any other
    /// result is as it was.
    pub(super) fn or_lost(
        &self,
        ctx: &dyn Calls,
        result: Result<String, Error>,
    ) -> Result<String, Error> {
        if result == Err(Error::Stale)
            && (self.refused(ctx)? || self.lost(ctx, self.stay()?.draft)?)
        {
            return self.stale_line(ctx, None);
        }
        result
    }

    /// The engine alone refuses an edit of bytes that are not UTF-8, so
    /// no flush finds that the Buffer moved on. A mended text needs to be
    /// loaded and not mended again.
    pub(super) fn refused_behind(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.message() != reovim_plugin_vim::NOT_UTF8 {
            return Ok(());
        }
        let stay = self.stay()?;
        // A text without a history has no head to be behind.
        let behind = || {
            peers::over(ctx, stay.draft)
                .and_then(|buffer| behind(ctx, buffer, stay.h, false))
                .is_ok_and(|behind| behind)
        };
        if !self.refused(ctx)? && !behind() {
            return Ok(());
        }
        self.stale(ctx, None, |_| Err(Error::Stale))
    }

    pub(super) fn restore_line(&self, line: usize) {
        if self.vim.borrow().position().0 + 1 != line {
            self.vim.borrow_mut().open_locator(&line.to_string());
        }
    }

    fn refresh_file(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
        discard: bool,
    ) -> Result<(), Error> {
        let generation = draft::Call(&mut ctx, h).generation()?;
        let job = if discard {
            outside::Call(&mut ctx, h).discard(generation)?
        } else {
            draft::Call(&mut ctx, h).refresh(generation)?
        };
        let reader = ctx.open(job, Rights::READ)?;
        let result = complete(|| {
            let bytes = ops::read(ctx, reader, 0, 128)?;
            let status: draft::Refresh = decode(&bytes)?;
            Ok((status.done, status.error))
        });
        ops::close(ctx, reader)?;
        result?;
        self.redrawn(ctx, rd)
    }

    /// The Server loads a file it reads from disk by pages; the draft has
    /// no text of its own to compare.
    fn load_large(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
    ) -> Result<(), Error> {
        let source = super::draft_source(ctx, rd)?.ok_or(Error::Unsupported)?;
        let buffer = peers::over(ctx, rd)?;
        // Over a head that is saved nothing is lost, however old this is.
        let head = (!saved(ctx, rd)?).then_some(h);
        load_source(ctx, (buffer, source), head)?;
        draft::Call(&mut ctx, h).reload()?;
        self.redrawn(ctx, rd)
    }

    /// The text of a draft loaded again, where it is the one shown. The
    /// line keeps its number, but the end of a selection stays on its text.
    fn redrawn(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.stay().is_ok_and(|stay| stay.draft == rd) {
            let normal = self.vim.borrow().mode() == crate::Mode::Normal;
            let line = self.vim.borrow().position().0 + 1;
            self.shown_again(ctx)?;
            normal.then(|| self.restore_line(line));
        }
        Ok(())
    }
}

/// Whether a directory is in the place of the file a Buffer is over.
fn replaced(ctx: &dyn Calls, source: Rd) -> Result<bool, Error> {
    Ok(reovim_text_api::directory(ctx, source)? == Some(true))
}

/// What is in the place of the file a Buffer is over, if it is no file.
fn in_place(
    ctx: &dyn Calls,
    source: Rd,
) -> Result<Option<&'static str>, Error> {
    if replaced(ctx, source)? {
        return Ok(Some("a directory now"));
    }
    let special = reovim_text_api::special(ctx, source);
    Ok(special.then_some("not a file or writable device now"))
}

/// Whether the Buffer has gone on from the head a draft holds, or with
/// `saved` also from the one that is on the disk.
fn behind(
    mut ctx: &dyn Calls,
    buffer: Rd,
    draft: Handle,
    saved: bool,
) -> Result<bool, Error> {
    let local = history::Call(&mut ctx, draft).current()?;
    let h = ctx.open(buffer, Rights::READ)?;
    let shared = history::Call(&mut ctx, h).current();
    ops::close(ctx, h)?;
    let shared = shared?;
    Ok(shared.head != local.head
        || saved && shared.published != local.published)
}

/// Whether the Server has no unsaved text for the Buffer of a draft.
fn saved(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    let now = peers::shared(ctx, draft)?;
    Ok(now.head == now.published)
}

/// What became of the Buffer since a draft was read from it.
#[derive(Clone, Copy, PartialEq)]
enum Moved {
    No,
    /// The same text, saved since.
    Saved,
    /// Another Client changed the text.
    On,
}

/// What another Client did to the Buffer of the draft `rd`. A refused
/// flush has found a change before; one still on its way will find it.
fn moved(mut ctx: &dyn Calls, rd: Rd, h: Handle) -> Result<Moved, Error> {
    let mut call = draft::Call(&mut ctx, h);
    if call.sync() == Err(Error::Stale) {
        return Ok(Moved::On);
    }
    let status = call.status()?;
    // Text the Server refused is ahead of it, not behind.
    if status.pending || status.uncertain || !status.error.is_empty() {
        return Ok(Moved::No);
    }
    let mine = history::Call(&mut ctx, h).current()?;
    let theirs = peers::shared(ctx, rd)?;
    Ok(if theirs.head != mine.head {
        Moved::On
    } else if theirs.published == mine.published {
        Moved::No
    } else {
        Moved::Saved
    })
}

fn dirty(mut ctx: &dyn Calls, h: Handle) -> Result<bool, Error> {
    let now = history::Call(&mut ctx, h).current()?;
    Ok(now.head != now.published)
}

/// Whether a large Buffer can no longer read the file it was opened on.
/// Only another program does that; an edit by a Client never does.
pub fn source_lost(mut ctx: &dyn Calls, buffer: Rd) -> Result<bool, Error> {
    let h = ctx.open(buffer, Rights::READ)?;
    let result = bytes::Call(&mut ctx, h).snapshot();
    ops::close(ctx, h)?;
    Ok(result == Err(Error::Stale))
}

/// Load the source over the head that `shown` holds, or over any head.
pub fn load_source(
    mut ctx: &dyn Calls,
    (buffer, source): (Rd, Rd),
    shown: Option<Handle>,
) -> Result<(), Error> {
    let h = ctx.open(buffer, Rights::READ | Rights::WRITE)?;
    let started = history::Call(&mut ctx, shown.unwrap_or(h))
        .current()
        .and_then(|now| {
            recovery::Call(&mut ctx, h).reload(recovery::Guard {
                source,
                head: now.head,
                published: now.published,
            })
        })
        .and_then(|job| ctx.open(job, Rights::READ));
    ops::close(ctx, h)?;
    let reader = started?;
    let result = complete(|| {
        let bytes = ops::read(ctx, reader, 0, 128)?;
        let status: refresh::Status = decode(&bytes)?;
        Ok((status.done, status.error))
    });
    ops::close(ctx, reader)?;
    result
}

fn complete(
    mut step: impl FnMut() -> Result<(bool, String), Error>,
) -> Result<(), Error> {
    // Two passes over the 64 MiB eager limit, plus admission and fences.
    for _ in 0..(2 * 4096 + 8) {
        let (done, error) = step()?;
        if done {
            return match error.as_str() {
                "" => Ok(()),
                "Stale" => Err(Error::Stale),
                "Gone" => Err(Error::Gone),
                "Denied" => Err(Error::Denied),
                "NoSpace" => Err(Error::NoSpace),
                "Unsupported" => Err(Error::Unsupported),
                "Closed" => Err(Error::Closed),
                _ => Err(Error::Invalid),
            };
        }
    }
    Err(Error::Busy)
}

/// The window a file is about to be shown in.
#[derive(Clone, Copy)]
pub enum Place {
    /// Opened by this command, which goes there next.
    New,
    Active,
    Other,
}

/// What a look at one file found.
enum Checked {
    Current,
    /// The draft took the text changed at this place.
    Loaded(&'static str),
    /// It is behind another Client, and keeps edits of its own.
    Kept,
}

#[derive(Default)]
struct Report {
    message: String,
    warning: Option<String>,
    /// The draft whose changed file the warning names.
    told: Option<Rd>,
}

impl Report {
    /// `place`: what is in the place of the file now.
    fn record(
        &mut self,
        (path, draft): (&str, Rd),
        result: &Result<Checked, Error>,
        place: Option<&str>,
    ) {
        if place.is_some() || result.is_err() {
            self.told = None;
        }
        let path = &*one_line(path);
        if let Some(place) = place {
            self.warning = Some(format!("\"{path}\" is {place}"));
            return;
        }
        match result {
            Ok(Checked::Current) => (),
            Ok(Checked::Loaded(place)) => {
                self.message = format!("\"{path}\" changed {place}, reloaded");
            }
            Ok(Checked::Kept) | Err(Error::Stale) => {
                self.told = Some(draft);
                self.warning = Some(format!(
                    "W12: Warning: File \"{path}\" has changed and the \
                     buffer was changed in Vim as well"
                ));
            }
            Err(error) => {
                self.warning = Some(file_failure(path, *error));
            }
        }
    }
}

const fn source_error(error: Error) -> Option<&'static str> {
    match error {
        Error::Gone => Some("file gone"),
        Error::Denied => Some("permission denied"),
        Error::NoSpace => Some("file too large or not enough space"),
        _ => None,
    }
}

fn file_failure(path: &str, error: Error) -> String {
    source_error(error).map_or_else(
        || format!("checktime: {path}: {error:?}"),
        |reason| format!("\"{path}\": {reason}"),
    )
}
