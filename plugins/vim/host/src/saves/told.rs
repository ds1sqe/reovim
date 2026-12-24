//! A forced write goes over what a row has told of, and nothing else.

use alloc::format;
use core::mem;

use reovim_client_api::outside;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{ops, store::version};

use super::landed::{Others, draft_of};
use super::{Content, Overwrite, file_error};
use crate::reload::Place;
use crate::{Editor, Handle, Stay, changes, draft_source, peers::over, theirs};

/// Where `draft` is, where the shared text is, and whether `draft` never
/// had that.
fn places(ctx: &dyn Calls, draft: Rd) -> Result<(u64, u64, bool), Error> {
    let shared = changes(ctx, over(ctx, draft)?)?.head;
    let known = theirs::known(ctx, draft, draft, shared)?;
    Ok((known.head, shared, known.base != shared))
}

/// Where `draft` is, and the edit elsewhere it is behind and never had.
fn unseen(ctx: &dyn Calls, draft: Rd) -> Result<Option<(u64, u64)>, Error> {
    let (here, shared, behind) = places(ctx, draft)?;
    Ok(behind.then_some((here, shared)))
}

/// The version of the file, where another program has changed it since the
/// draft over it was read.
fn changed(
    mut ctx: &dyn Calls,
    draft: Rd,
    source: Rd,
) -> Result<Option<u64>, Error> {
    let known = |rd, api| Ok(ops::info(ctx, rd)?.apis.contains(&api));
    if !known(draft, outside::hash())? || !known(source, version::hash())? {
        return Ok(None);
    }
    let h = ctx.open(draft, Rights::READ)?;
    let changed = outside::Call(&mut ctx, h).changed();
    ops::close(ctx, h)?;
    if !changed? {
        return Ok(None);
    }
    let h = ctx.open(source, Rights::READ)?;
    let version = version::Call(&mut ctx, h).capture();
    ops::close(ctx, h)?;
    version.map(Some)
}

impl Editor {
    /// What `ask` finds, and nothing where it cannot be read. An ask that
    /// was given up twice found nothing out, also where the server speaks
    /// again by now. There may be something to tell, so no write goes over
    /// it unasked: that is `Busy`.
    pub(super) fn found<T>(
        &self,
        ctx: &dyn Calls,
        ask: impl Fn() -> Result<Option<T>, Error>,
    ) -> Result<Option<T>, Error> {
        let given_up = |found: &Result<Option<T>, Error>| {
            matches!(found, Err(Error::Busy | Error::Cancelled))
        };
        let mut found = ask();
        if given_up(&found) && !self.unanswered(ctx) {
            found = ask();
        }
        if given_up(&found) {
            return Err(Error::Busy);
        }
        Ok(found.ok().flatten())
    }

    /// The head of the shared text, 0 where it cannot be read, and whether
    /// another Client made an edit that `draft` never had.
    pub(super) fn shared(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(u64, bool), Error> {
        let found = self.found(ctx, || places(ctx, draft).map(Some))?;
        Ok(found.map_or((0, false), |(_, shared, behind)| (shared, behind)))
    }

    /// The row says W12 of `draft`. An edit that came later is not told by
    /// the same words said again, and asking for it would cost a message
    /// at every key.
    pub(crate) fn told_behind(&self, ctx: &dyn Calls, draft: Rd) {
        let Ok((here, told)) = self.told_here(ctx, draft) else { return };
        if told {
            return;
        }
        self.told_now(ctx, draft);
        // No `!` writes a view, so only where it is counts.
        if self.mounted_file(draft).is_some() {
            self.unwritten.borrow_mut().elsewhere.insert(draft, (here, here));
        }
    }

    /// Where `draft` is, and whether W12 told of an edit elsewhere since.
    fn told_here(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(u64, bool), Error> {
        let file = self.mounted_file(draft).map_or(draft, |(file, _)| file);
        let here = theirs::known(ctx, file, draft, 0)?.head;
        let told = self.unwritten.borrow().elsewhere.get(&draft).copied();
        Ok((here, told.is_some_and(|(at, _)| at == here)))
    }

    /// The person asked how `draft` stands, so the answer tells of the
    /// newest edit too.
    pub(crate) fn told_now(&self, ctx: &dyn Calls, draft: Rd) {
        if let Ok(Some(edit)) = unseen(ctx, draft) {
            self.unwritten.borrow_mut().elsewhere.insert(draft, edit);
        }
    }

    /// The edits sent before a command that changes no text. A draft that
    /// is behind keeps them, in every window that shows it, so nothing
    /// waits for that. The row says W12 unless it has: the edit may have
    /// been typed just before the command, which can leave the window.
    pub(crate) fn sent_or_kept(
        &self,
        ctx: &dyn Calls,
        next: Place,
    ) -> Result<(), Error> {
        match self.sync(ctx) {
            Err(Error::Stale) => {}
            other => return other,
        }
        let draft = self.stay()?.draft;
        if self.told_here(ctx, draft)?.1 {
            return Ok(());
        }
        if !matches!(next, Place::Other) {
            return self.warn_stale(ctx, None);
        }
        self.told_behind(ctx, draft);
        let name = self.file_name(ctx, draft);
        self.fails(&format!(
            "W12: {name} changed in another Client, mine kept"
        ));
        Ok(())
    }

    fn unsent_view(&self, ctx: &dyn Calls, draft: Rd) -> bool {
        self.mounted_file(draft)
            .is_some_and(|(file, _)| theirs::unsent(ctx, file, draft))
    }

    /// Whether showing another file in place of `stay` drops edits: those
    /// of a text stay with its draft, those of a view go with its window.
    pub(crate) fn edits_go(&self, ctx: &dyn Calls, stay: &Stay) -> bool {
        self.last_mounted_window(stay) && self.unsent_view(ctx, stay.draft)
    }

    /// Closing the last window of a view drops its draft. One that is
    /// behind has edits that nobody else has, so the window stays. Those
    /// that close together are asked for in turn, from the `first` on, so
    /// the last of them that shows the view answers for all.
    pub(crate) fn keeps_view(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
        (active, first): (bool, bool),
    ) -> Result<(), Error> {
        let mut group = mem::take(&mut self.unwritten.borrow_mut().group);
        if first {
            group.clear();
        }
        group.push(stay.window);
        self.unwritten.borrow_mut().group.clone_from(&group);
        if stay.mounted.get().is_none() {
            return Ok(());
        }
        if active {
            // What was just typed may be refused only now.
            self.sent_or_kept(ctx, Place::Active)?;
        }
        let shown = self.stays.borrow().values().any(|other| {
            other.draft == stay.draft && !group.contains(&other.window)
        });
        if shown || !self.unsent_view(ctx, stay.draft) {
            return Ok(());
        }
        self.unwritten.borrow_mut().closing = Some(stay.draft);
        Err(Error::Stale)
    }

    /// Whether a forced write of `draft` would go over an edit elsewhere
    /// that no row has told of. The row tells it now, and the same write
    /// given again goes through.
    pub(super) fn tells_behind(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        let Some(edit) = self.found(ctx, || unseen(ctx, draft))? else {
            return Ok(false);
        };
        if self.unwritten.borrow().elsewhere.get(&draft) == Some(&edit) {
            return Ok(false);
        }
        let current = self.stay()?.draft;
        self.warn_stale(ctx, (draft != current).then_some(draft))?;
        self.unwritten.borrow_mut().elsewhere.insert(draft, edit);
        Ok(true)
    }

    /// The row after a write that `overwrite` prepared says what it is over.
    pub(super) fn goes_over(&self, watched: bool, overwrite: &Overwrite) {
        if let Some(write) = self.writing.borrow_mut().as_mut()
            && watched
            && matches!(overwrite, Overwrite::Staged(true))
        {
            write.others = write.others.max(Others::Replaced);
        }
    }

    /// A row tells of the change on the disk of the file under `draft`.
    /// False when there is none, or one did already. A file that is gone
    /// or cannot be read has nothing to write over.
    pub(crate) fn tells(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        let changed = self.found(ctx, || self.changed_file(ctx, draft))?;
        let Some((source, version)) = changed else { return Ok(false) };
        let told = &mut self.unwritten.borrow_mut().told;
        Ok(told.insert(source, version) != Some(version))
    }

    /// The file under `draft` and its version, where that is a new one.
    fn changed_file(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<Option<(Rd, u64)>, Error> {
        let (draft, source) = self.file_of(ctx, draft)?;
        let Some(source) = source else { return Ok(None) };
        let version = changed(ctx, draft, source)?;
        Ok(version.map(|version| (source, version)))
    }

    /// The draft and the file that a save of `draft` writes.
    fn file_of(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(Rd, Option<Rd>), Error> {
        Ok(match self.mounted_file(draft) {
            Some((original, view)) => (original, Some(view.source)),
            None => (draft, draft_source(ctx, draft)?),
        })
    }

    /// The version of the file under `draft` that a row told of last, or 0.
    /// The server lands a forced write over no other change.
    pub(super) fn told_version(&self, ctx: &dyn Calls, draft: Rd) -> u64 {
        let source = self.file_of(ctx, draft).ok().and_then(|(_, rd)| rd);
        let told = &self.unwritten.borrow().told;
        source.and_then(|rd| told.get(&rd).copied()).unwrap_or(0)
    }

    /// A write of `content` was refused for `cause`, which the row says.
    /// Another `target` is no file of the draft.
    pub(super) fn told_by(
        &self,
        ctx: &dyn Calls,
        (target, content): (Option<Rd>, Content),
        cause: &str,
    ) {
        if cause == reovim_text_api::SOURCE_CHANGED
            && let Some(draft) = draft_of(target, content)
        {
            // Not told where the server is silent: `!` asks once more.
            let _ = self.tells(ctx, draft);
        }
    }

    /// Whether the row tells now, and so for the first time, of a change
    /// that a forced write of `draft` would go over. A large file whose
    /// old bytes went with that change cannot be written: W12 says so.
    pub(super) fn tells_first(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        let first =
            self.lost(ctx, draft) != Ok(true) && self.tells(ctx, draft)?;
        if first {
            let named = self.named(ctx, None, Content::Buffer(draft));
            let cause = reovim_text_api::SOURCE_CHANGED;
            self.fails(&file_error(&named, cause));
        }
        Ok(first)
    }

    /// What a write that is `forced` over the draft's own file goes over.
    pub(super) fn overwriting(
        &self,
        ctx: &dyn Calls,
        (draft, h): (Rd, Handle),
        forced: bool,
    ) -> Result<Overwrite, Error> {
        if !forced {
            return Ok(Overwrite::Ordinary);
        }
        if self.tells_first(ctx, draft)? {
            return Ok(Overwrite::Refused);
        }
        self.prepare_overwrite(ctx, draft, h)
    }
}
