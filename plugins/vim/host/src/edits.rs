//! What the engine changed, on its way to the draft.

use alloc::vec;
use alloc::vec::Vec;
use core::iter::once;
use core::ops::Range;

use reovim_kernel_interface::{Calls, Error, Handle};
use reovim_plugin_vim::{CHANGE, PART, cuts};

use crate::{Edit, Editor, draft, text};

/// Why the server refused an edit it was sent, if it did.
fn refused(mut ctx: &dyn Calls, h: Handle) -> Result<Option<Error>, Error> {
    let status = draft::Call(&mut ctx, h).status()?;
    Ok(match &*status.error {
        "invalid" => Some(Error::Invalid),
        "denied" => Some(Error::Denied),
        _ => None,
    })
}

impl Editor {
    /// The draft flushed: what it holds goes down as one revision, or
    /// `Stale` where the server refused it and this Client does not keep
    /// its own text — read by [`Self::stale`], the one place that answer
    /// is read.
    pub(crate) fn sync(&self, ctx: &dyn Calls) -> Result<(), Error> {
        match self.flushed(ctx) {
            Err(Error::Stale) if self.keeps_mine(ctx)? => self.flushed(ctx),
            result => result,
        }
    }

    fn flushed(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let h = self.handle()?;
        if let Some(error) = refused(ctx, h)? {
            return Err(error);
        }
        let mut call = draft::Call(&mut ctx, h);
        let before = call.generation()?;
        let draft = self.stay()?.draft;
        if self.kept.get() == Some((draft, before)) {
            self.edits_taken(false);
            return Ok(());
        }
        let sent = call.sync();
        if sent == Err(Error::NoSpace) {
            return self.keep_refused(ctx, (draft, h), before);
        }
        sent?;
        let status = call.status()?;
        self.edits_taken(status.pending);
        self.flush_message(h, &status);
        let after = call.generation()?;
        if after != before {
            self.canonical(ctx, h, before, after)?;
        }
        self.count_state(ctx, &status)
    }

    /// Take back an edit that the server refused after it was sent, with
    /// what was made since. `false` where it refused none.
    pub(crate) fn refused_later(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let refused = refused(ctx, self.handle()?)?.is_some();
        if refused {
            self.stale(ctx, Some(crate::EDIT), |ctx| self.sync(ctx))?;
        }
        Ok(refused)
    }

    pub(crate) fn flush_message(&self, h: Handle, status: &draft::Status) {
        if status.message.is_empty() || status.notice == 0 {
            return;
        }
        let notice = (h, status.notice);
        if self.flush_notice.get() == Some(notice) {
            return;
        }
        self.flush_notice.set(Some(notice));
        self.says(&status.message);
    }

    /// `edit` into the revision the draft holds. The first of the two
    /// flushes: one that does not join ends the revision that was
    /// there, whatever made it.
    pub(crate) fn send(
        &self,
        ctx: &dyn Calls,
        edit: &Edit,
    ) -> Result<(), Error> {
        if edit.text.len() > CHANGE {
            return Err(Error::Invalid);
        }
        self.replace(ctx, edit.join, parts(plain(edit)))?;
        self.repl_moved(edit);
        Ok(())
    }

    /// Those edits, in order, as a repeat replayed them. The draft
    /// reads its whole text for each call it takes, so a batch over
    /// many lines goes as one edit; a transcript follows it line by
    /// line. A batch wider than a draft keeps pending leaves out the
    /// widest stretches between its changes, and is still one call. The
    /// engine has refused one that does not fit: nothing of it is sent.
    pub(crate) fn send_each(
        &self,
        ctx: &dyn Calls,
        edits: &[Edit],
    ) -> Result<(), Error> {
        let whole = self.vim.borrow().whole(edits);
        let Some(whole) = whole else {
            return edits.iter().try_for_each(|edit| self.send(ctx, edit));
        };
        let cuts = cuts(edits).ok_or(Error::Invalid)?;
        self.replace(ctx, whole.join, drawn(edits, &cuts, &whole))?;
        for edit in edits {
            self.repl_moved(edit);
        }
        Ok(())
    }

    /// `edits` in one call: they land together or not at all. Every edit
    /// goes this way, so each change is told that the draft has it.
    fn replace(
        &self,
        ctx: &dyn Calls,
        join: bool,
        edits: Vec<text::Edit>,
    ) -> Result<(), Error> {
        if !join {
            self.flush_before(ctx)?;
        }
        self.put(ctx, join, edits)?;
        self.stay()?.warned.set(false);
        if !join {
            self.vim.borrow_mut().sent();
        }
        Ok(())
    }

    /// A draft that is behind keeps an edit all the same, and the row says
    /// so once it is done. But a macro or a repeat that finds it behind
    /// stops there: nobody has seen W12 yet.
    fn flush_before(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let known = self.refused(ctx)?;
        let typed = !self.vim.borrow().fed();
        match self.sync(ctx) {
            Err(Error::Stale) if known || typed => Ok(()),
            other => other,
        }
    }

    /// Only for [`Self::replace`]: the way each kind of edit goes.
    fn put(
        &self,
        mut ctx: &dyn Calls,
        join: bool,
        mut edits: Vec<text::Edit>,
    ) -> Result<(), Error> {
        if let Some(write) = self.pair_edit.get() {
            let mut edits = edits.into_iter();
            return edits.try_for_each(|e| self.pair_send(ctx, e, write));
        }
        if join
            && self.vim.borrow().inserts_block()
            && let [edit] = &*edits
        {
            return self.compose(ctx, edit.clone());
        }
        let mut draft = text::Call(&mut ctx, self.handle()?);
        match edits.pop() {
            Some(edit) if edits.is_empty() => draft.replace(edit),
            last => {
                edits.extend(last);
                draft.replace_many(text::Many { expected: 0, edits })
            }
        }
    }

    /// `edit` as part of the letters typed before it. A draft takes 256
    /// edits for one undo step, and the `c` of a block may be nearly all
    /// of them, so its letters are not one each.
    fn compose(
        &self,
        mut ctx: &dyn Calls,
        edit: text::Edit,
    ) -> Result<(), Error> {
        let mut draft = draft::Call(&mut ctx, self.handle()?);
        let expected_generation = draft.generation()?;
        let text::Edit { at, len, text } = edit;
        draft.replace_pending(draft::PendingEdit {
            expected_generation,
            at,
            len,
            text,
        })
    }
}

/// Where a changed stretch stood in the text before the batch, and
/// where its text stands in the batch's whole edit.
struct Place {
    old: Range<u64>,
    new: Range<usize>,
}

fn places(edits: &[Edit], whole: &Edit) -> Vec<Place> {
    let mut end = whole.text.len();
    let mut below = whole.at + whole.len;
    let place = |edit: &Edit| {
        let old = edit.at..edit.at + edit.len;
        end -= usize::try_from(below - old.end).expect("within the text");
        let new = end - edit.text.len()..end;
        (below, end) = (old.start, new.start);
        Place { old, new }
    };
    edits.iter().map(place).collect()
}

/// `edits`, bottom-up, cut before each of `cuts`, each run of them as one
/// edit with the text of `whole` between them, in parts.
fn drawn(edits: &[Edit], cuts: &[usize], whole: &Edit) -> Vec<text::Edit> {
    if cuts.is_empty() {
        return parts(plain(whole));
    }
    let places = places(edits, whole);
    let starts = once(0).chain(cuts.iter().copied());
    let ends = cuts.iter().copied().chain(once(places.len()));
    let run = |(start, end): (usize, usize)| {
        let (low, top) = (&places[start], &places[end - 1]);
        parts(text::Edit {
            at: top.old.start,
            len: low.old.end - top.old.start,
            text: whole.text[top.new.start..low.new.end].into(),
        })
    };
    starts.zip(ends).flat_map(run).collect()
}

fn plain(edit: &Edit) -> text::Edit {
    text::Edit { at: edit.at, len: edit.len, text: edit.text.clone() }
}

/// `edit` in parts a call can carry: the first takes what it removes
/// and each later one goes right after the one before it.
fn parts(edit: text::Edit) -> Vec<text::Edit> {
    if edit.text.len() <= PART {
        return vec![edit];
    }
    let text::Edit { mut at, mut len, text } = edit;
    let mut rest = text.as_str();
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let (part, after) = rest.split_at(rest.floor_char_boundary(PART));
        parts.push(text::Edit { at, len, text: part.into() });
        at += part.len() as u64;
        (len, rest) = (0, after);
    }
    parts
}
