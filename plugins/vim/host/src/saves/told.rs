//! A forced write goes over what a row has told of, and nothing else.

use reovim_client_api::outside;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{ops, store::version};

use super::{Content, Overwrite, file_error, landed::Others};
use crate::{Editor, Handle, changes, draft_source, peers::over, theirs};

/// Where `draft` is, and the edit elsewhere it is behind and never had.
pub(super) fn unseen(ctx: &dyn Calls, draft: Rd) -> Option<(u64, u64)> {
    let shared =
        over(ctx, draft).and_then(|buffer| changes(ctx, buffer)).ok()?.head;
    let known = theirs::known(ctx, draft, draft, shared).ok()?;
    (known.base != shared).then_some((known.head, shared))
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
    /// The row says W12 of `draft`. An edit that came later is not told by
    /// the same words said again, and asking for it would cost a message
    /// at every key.
    pub(crate) fn told_behind(&self, ctx: &dyn Calls, draft: Rd) {
        let Ok(here) = theirs::known(ctx, draft, draft, 0) else { return };
        let told = self.unwritten.borrow().elsewhere.get(&draft).copied();
        if told.is_none_or(|(at, _)| at != here.head) {
            self.told_now(ctx, draft);
        }
    }

    /// The person asked how `draft` stands, so the answer tells of the
    /// newest edit too.
    pub(crate) fn told_now(&self, ctx: &dyn Calls, draft: Rd) {
        if let Some(edit) = unseen(ctx, draft) {
            self.unwritten.borrow_mut().elsewhere.insert(draft, edit);
        }
    }

    /// Whether a forced write of `draft` would go over an edit elsewhere
    /// that no row has told of. The row tells it now, and the same write
    /// given again goes through.
    pub(super) fn tells_behind(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<bool, Error> {
        let Some(edit) = unseen(ctx, draft) else { return Ok(false) };
        let told = self.unwritten.borrow_mut().elsewhere.insert(draft, edit);
        if told == Some(edit) {
            return Ok(false);
        }
        let current = self.stay()?.draft;
        self.warn_stale(ctx, (draft != current).then_some(draft))?;
        Ok(true)
    }

    /// The row after a write that `overwrite` prepared says what it is over.
    pub(super) fn goes_over(&self, watched: bool, overwrite: &Overwrite) {
        if let Some(write) = self.writing.borrow_mut().as_mut()
            && watched
            && matches!(overwrite, Overwrite::Staged(true))
        {
            write.others = Others::Replaced;
        }
    }

    /// A row tells of the change on the disk of the file under `draft`.
    /// False when there is none, or one did already. A file that is gone
    /// or cannot be read has nothing to write over.
    pub(crate) fn tells(&self, ctx: &dyn Calls, draft: Rd) -> bool {
        let mounted = self.mounted_file(draft);
        let file = mounted
            .map(|(original, view)| (original, view.source))
            .or_else(|| Some((draft, draft_source(ctx, draft).ok()??)));
        let Some((draft, source)) = file else { return false };
        let Ok(Some(version)) = changed(ctx, draft, source) else {
            return false;
        };
        let told = &mut self.unwritten.borrow_mut().told;
        told.insert(source, version) != Some(version)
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
            && let (None, Content::Buffer(draft)) = (target, content)
        {
            self.tells(ctx, draft);
        }
    }

    /// Whether the row tells now, and so for the first time, of a change
    /// that a forced write of `draft` would go over. A large file whose
    /// old bytes went with that change cannot be written: W12 says so.
    pub(super) fn tells_first(&self, ctx: &dyn Calls, draft: Rd) -> bool {
        let first = self.lost(ctx, draft) != Ok(true) && self.tells(ctx, draft);
        if first {
            let named = self.named(ctx, None, Content::Buffer(draft));
            let cause = reovim_text_api::SOURCE_CHANGED;
            self.fails(&file_error(&named, cause));
        }
        first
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
        if self.tells_first(ctx, draft) {
            return Ok(Overwrite::Refused);
        }
        self.prepare_overwrite(ctx, draft, h)
    }
}
