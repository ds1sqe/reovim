//! A forced write goes over what a row has told of, and nothing else.

use reovim_kernel_interface::{Calls, Error, Rd};

use super::{Overwrite, landed::Others};
use crate::{Editor, changes, peers::over, theirs};

/// Where `draft` is, and the edit elsewhere it is behind and never had.
pub(super) fn unseen(ctx: &dyn Calls, draft: Rd) -> Option<(u64, u64)> {
    let shared =
        over(ctx, draft).and_then(|buffer| changes(ctx, buffer)).ok()?.head;
    let known = theirs::known(ctx, draft, draft, shared).ok()?;
    (known.base != shared).then_some((known.head, shared))
}

impl Editor {
    /// The row says W12 of `draft`. An edit that came later is not told by
    /// the same words said again, and asking for it would cost a message
    /// at every key.
    pub(crate) fn told_behind(&self, ctx: &dyn Calls, draft: Rd) {
        let Ok(here) = theirs::known(ctx, draft, draft, 0) else { return };
        let told = self.unwritten.borrow().elsewhere.get(&draft).copied();
        if told.is_none_or(|(at, _)| at != here.head)
            && let Some(edit) = unseen(ctx, draft)
        {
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
}
