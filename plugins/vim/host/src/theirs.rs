//! `:e` and `:e!` over edits that another Client has not saved. The first
//! `:e!` shows them and says so; the next in a row loads the file over them.

use super::reload::{load_source, source_lost};
use super::{Calls, Editor, Error, Handle, Rd, Rights, STALE, decode, ops};
use alloc::format;
use reovim_client_api::{draft, one_line, outside};
use reovim_text_api::history;

const KEPT: &str = "W12: unsaved edits elsewhere: :e! drops them";

#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Theirs,
    /// An older text, or an edit that was refused.
    Older,
    /// Their text, which is no longer what this window took from the disk:
    /// they saved or loaded another and went back. Nothing to show first.
    Past,
}

struct Theirs {
    buffer: Rd,
    source: Rd,
    shown: Shown,
    /// Edits made here that are not saved either.
    own: bool,
    /// `:e` has spoken of their edits and they made none since.
    told: bool,
}

fn current(mut ctx: &dyn Calls, h: Handle) -> Result<history::Current, Error> {
    history::Call(&mut ctx, h).current()
}

fn opened<T>(
    ctx: &dyn Calls,
    rd: Rd,
    ask: impl FnOnce(Handle) -> Result<T, Error>,
) -> Result<T, Error> {
    let h = ctx.open(rd, Rights::READ)?;
    let result = ask(h);
    ops::close(ctx, h)?;
    result
}

/// Where `draft`, over `file`, is, and whether it had the edit `head`.
pub fn known(
    mut ctx: &dyn Calls,
    file: Rd,
    draft: Rd,
    head: u64,
) -> Result<outside::Known, Error> {
    opened(ctx, file, |h| {
        outside::Call(&mut ctx, h).known(outside::Seen { draft, head })
    })
}

/// Whether `draft`, a view of `file`, holds an edit that was not sent.
pub fn unsent(ctx: &dyn Calls, file: Rd, draft: Rd) -> bool {
    known(ctx, file, draft, 0).is_ok_and(|known| known.edited)
}

impl Editor {
    /// Whether `:e` ended here, as another Client has unsaved edits.
    pub(super) fn edit_past(
        &self,
        ctx: &dyn Calls,
        bang: bool,
    ) -> Result<bool, Error> {
        let Some(theirs) = self.theirs(ctx)? else { return Ok(false) };
        if theirs.own && !bang {
            return Ok(false);
        }
        let stay = self.stay()?;
        // The old bytes of a large file can be gone: nothing to show then.
        let lost = source_lost(ctx, theirs.buffer)?;
        // Edits made since are dropped first, and theirs are shown again.
        let past = theirs.shown == Shown::Past;
        let next = bang && (past || theirs.told && (lost || !theirs.own));
        if next && self.drop_theirs(ctx, &theirs, lost)? {
            return Ok(true);
        }
        let behind = theirs.shown == Shown::Older;
        if theirs.own && !behind && !lost {
            self.discard_file(ctx, stay.draft)?;
        }
        if behind && !lost {
            self.take(ctx, stay.draft)?;
        } else if !lost {
            self.reload(ctx, true)?;
        }
        let now = opened(ctx, theirs.buffer, |h| current(ctx, h))?;
        stay.told.set((now.head, now.published));
        self.fails(KEPT);
        Ok(true)
    }

    /// Show their edits as what a discard of later ones returns to.
    fn take(&self, mut ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        let file = self.mounted_file(draft).map_or(draft, |(rd, _)| rd);
        let h = ctx.open(file, Rights::WRITE)?;
        let result = outside::Call(&mut ctx, h).take(draft);
        ops::close(ctx, h)?;
        result?;
        self.shown_again(ctx)
    }

    /// The unsaved edits of another Client that `:e` would drop.
    fn theirs(&self, mut ctx: &dyn Calls) -> Result<Option<Theirs>, Error> {
        let stay = self.stay()?;
        let mounted = self.mounted_file(stay.draft);
        let original = mounted.as_ref().map_or(stay.draft, |(rd, _)| *rd);
        let Some(source) = super::draft_source(ctx, original)? else {
            return Ok(None);
        };
        if !ops::info(ctx, original)?.apis.contains(&outside::hash()) {
            return Ok(None);
        }
        let status = draft::Call(&mut ctx, stay.h).status()?;
        let refused = status.error == STALE;
        // An edit under way has its own words, and asks nobody.
        if self.writing.borrow().is_some()
            || (!refused && (status.pending || status.uncertain))
        {
            return Ok(None);
        }
        let buffer = match mounted {
            Some((_, view)) => view.buffer,
            None => {
                decode(&ops::bytes(ctx, ops::lookup(ctx, original, "over")?)?)?
            }
        };
        let shared = opened(ctx, buffer, |h| current(ctx, h))?;
        if shared.head == shared.published {
            self.taken_back(ctx, original, buffer, shared.head)?;
            return Ok(None);
        }
        let (seen, published) = stay.told.get();
        let seen = if published == shared.published { seen } else { 0 };
        let local = known(ctx, original, stay.draft, seen)?;
        let behind = shared.head != local.head;
        let base = local.base;
        let told = seen != 0
            && if behind { seen == shared.head } else { seen == base };
        // A view opened over edits of the text below it has a base too.
        let below = !told && original != stay.draft && {
            let text = known(ctx, original, original, seen)?;
            text.head == base && text.base != base
        };
        let shown = if behind {
            Shown::Older
        } else if shared.published != local.published {
            Shown::Past
        } else {
            Shown::Theirs
        };
        if shown == Shown::Theirs && (base == 0 || below) {
            return Ok(None);
        }
        Ok(Some(Theirs {
            buffer,
            source,
            shown,
            own: local.edited
                || ![base, local.published, shared.published]
                    .contains(&local.head),
            told,
        }))
    }

    /// Show the shared text again where this window shows edits that the
    /// other Client took back since, and none of its own on top.
    fn taken_back(
        &self,
        ctx: &dyn Calls,
        original: Rd,
        buffer: Rd,
        head: u64,
    ) -> Result<(), Error> {
        let stay = self.stay()?;
        let seen = stay.told.get().0;
        if [0, head].contains(&seen) {
            return Ok(());
        }
        let local = known(ctx, original, stay.draft, seen)?;
        if seen != local.head || local.edited || source_lost(ctx, buffer)? {
            return Ok(());
        }
        self.reload(ctx, true)
    }

    /// Load the file over their edits and tell every Client, or answer
    /// false when they went on since: that is shown first.
    fn drop_theirs(
        &self,
        ctx: &dyn Calls,
        theirs: &Theirs,
        lost: bool,
    ) -> Result<bool, Error> {
        let seen = current(ctx, self.handle()?)?.head;
        if theirs.shown == Shown::Past && !lost {
            // The load compares the saved state too, which moved on.
            self.reload(ctx, true)?;
        }
        // Edits made since the text shown here are not dropped unseen.
        // Untested: no test can put an edit between these two reads.
        if current(ctx, self.handle()?)?.head != seen {
            return Ok(false);
        }
        let shown = (!lost).then_some(self.handle()?);
        let file = (theirs.buffer, theirs.source);
        let loaded =
            self.with_room(ctx, file.1, || load_source(ctx, file, shown));
        if loaded == Err(Error::Stale) {
            return Ok(false);
        }
        loaded?;
        let line = self.vim.borrow().position().0 + 1;
        self.reload(ctx, true)?;
        self.restore_line(line);
        let root = ops::where_is(ctx, self.root.get().unwrap_or(super::ROOT))?;
        let path = self.listed_path(ctx, &root, theirs.source)?;
        let path = one_line(&path);
        // A warning in the shared log is shown on the row of every Client.
        let line = format!("\"{path}\" loaded again: unsaved edits dropped");
        super::logged(ctx, 4, &line)?;
        Ok(true)
    }

    /// Recover the shared head after a refused edit, or for a draft
    /// without an external source.
    pub(super) fn reload(
        &self,
        mut ctx: &dyn Calls,
        bang: bool,
    ) -> Result<(), Error> {
        if !bang {
            self.sync(ctx)?;
        }
        draft::Call(&mut ctx, self.handle()?).reload()?;
        self.shown_again(ctx)
    }

    /// The shared text, without what this window had not sent.
    pub(super) fn shown_again(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.vim.borrow_mut().dropped();
        self.unwritten.borrow_mut().kept.remove(&self.stay()?.draft);
        self.reloaded(ctx)
    }
}
