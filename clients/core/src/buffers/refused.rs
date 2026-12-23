//! A revision the Server has no room for stays in the draft.
//!
//! What was typed is pending until the Server takes it. Each later
//! flush sends all of it again as one revision, so the Server cannot
//! undo one change of it: the steps back and on are the draft's own.

use alloc::boxed::Box;

use reovim_kernel_interface::{Error, Kind, Rd, spliced};

use reovim_text_api::translate;

use super::{
    Buffers, Calls, Draft, EDITS, Freeze, PENDING_BYTES, Rc, Vec, draft, text,
};

/// The text one edit carries, as a large change is sent in slices.
const SLICE: usize = 65_536;

/// One change the Server refused: `old` at `at` became `new`.
struct Change {
    at: usize,
    old: Vec<u8>,
    new: Vec<u8>,
}

impl Change {
    /// From the first character that differs to the last.
    fn between(old: &[u8], new: &[u8]) -> Self {
        let same = |(a, b): &(&u8, &u8)| a == b;
        let inside = |at: Option<&u8>| at.is_some_and(|b| b & 0xc0 == 0x80);
        let mut at = old.iter().zip(new).take_while(same).count();
        while at > 0 && (inside(old.get(at)) || inside(new.get(at))) {
            at -= 1;
        }
        let (old, new) = (&old[at..], &new[at..]);
        let tail = old.iter().rev().zip(new.iter().rev());
        let mut tail = tail.take_while(same).count();
        while tail > 0 && inside(old.get(old.len() - tail)) {
            tail -= 1;
        }
        Self {
            at,
            old: old[..old.len() - tail].to_vec(),
            new: new[..new.len() - tail].to_vec(),
        }
    }

    /// The edits that make it again. A text written over is only the runs
    /// that differ: a view may have parts between that no edit can touch.
    fn edits(&self) -> Option<Vec<text::Edit>> {
        if self.old.len() == self.new.len()
            && let Some(runs) = runs(self)
        {
            return Some(runs);
        }
        let mut rest = str::from_utf8(&self.new).ok()?;
        let (mut at, mut len) = (self.at as u64, self.old.len() as u64);
        let mut edits = Vec::new();
        while len > 0 || !rest.is_empty() {
            let (text, more) = rest.split_at(rest.floor_char_boundary(SLICE));
            edits.push(text::Edit { at, len, text: text.into() });
            (at, len, rest) = (at + text.len() as u64, 0, more);
        }
        Some(edits)
    }
}

fn runs(change: &Change) -> Option<Vec<text::Edit>> {
    let (old, new) = (&change.old, &change.new);
    let (mut at, mut edits) = (0, Vec::new());
    loop {
        let pairs = || old[at..].iter().zip(&new[at..]);
        let Some(skip) = pairs().position(|(a, b)| a != b) else {
            return Some(edits);
        };
        let rest = pairs().skip(skip);
        let len = rest.take_while(|(a, b)| a != b).count();
        let run = at + skip..at + skip + len;
        if edits.len() == EDITS || len > SLICE {
            return None;
        }
        str::from_utf8(&old[run.clone()]).ok()?;
        let text = str::from_utf8(&new[run.clone()]).ok()?.into();
        let at_text = (change.at + run.start) as u64;
        edits.push(text::Edit { at: at_text, len: len as u64, text });
        at = run.end;
    }
}

/// The changes since the last revision the Server took.
// ponytail: holds every refused change, however many; drop the oldest
// steps if a draft ever stays refused long enough for that to matter.
pub(super) struct Refused {
    /// The draft at the last refusal, or after the last step.
    bytes: Rc<Vec<u8>>,
    /// The stored revision under the changes, and the newest one then:
    /// what was taken back returns only there, and not once anyone has
    /// stored another change.
    on: Option<(u64, u64)>,
    done: Vec<Change>,
    undone: Vec<Change>,
}

impl Refused {
    /// Whether a change of these is in the draft, not taken back.
    pub(super) const fn holds(&self) -> bool {
        !self.done.is_empty()
    }
}

impl Draft {
    /// A full queue is not the Server's answer: it empties by itself.
    fn waits(&self) -> bool {
        self.flush.is_some()
            || !self.queued.is_empty()
            || self.freeze != Freeze::Idle
    }

    /// The Server refused what is pending: what changed since the last
    /// refusal is one step of undo. `false` where nothing did.
    fn refuse(&mut self) -> bool {
        if self.waits() {
            return false;
        }
        let Some(working) = &self.working else { return false };
        let held = self.refused.take_if(|r| r.holds());
        let mut refused = held.unwrap_or_else(|| {
            let (bytes, on) = (working.base(), self.stored());
            let (done, undone) = (Vec::new(), Vec::new());
            Box::new(Refused { bytes, on, done, undone })
        });
        let new = refused.bytes != self.bytes;
        if new {
            refused.done.push(Change::between(&refused.bytes, &self.bytes));
            refused.undone.clear();
            refused.bytes = self.bytes.clone();
        }
        self.refused = Some(refused);
        new
    }

    /// The Server's head and its newest revision, as last read.
    fn stored(&self) -> Option<(u64, u64)> {
        let tree = self.tree.as_ref()?;
        let newest = tree.nodes.iter().map(|node| node.id).max()?;
        Some((tree.head, newest))
    }

    /// The Server has what was pending, now its head. What was taken back
    /// before that still goes on from there; after a new change it is
    /// gone.
    pub(super) fn stored_refused(&mut self) {
        let on = self.stored();
        self.refused.take_if(|r| !r.holds());
        if let Some(refused) = &mut self.refused {
            refused.done.clear();
            refused.on = on;
        }
    }

    /// Whether the draft holds a change the Server refused.
    pub(super) fn holds_refused(&self) -> bool {
        self.refused.as_ref().is_some_and(|r| r.holds())
    }

    /// Pending edits as the refused changes and what was typed since, or
    /// one that spans every changed byte where those are too many.
    fn compact(&mut self) -> Result<(), Error> {
        let working = self.working.as_ref().ok_or(Error::Invalid)?;
        let base = working.base();
        let refused = self.refused.as_ref().filter(|r| r.holds());
        let done = refused.map_or(&[][..], |r| r.done.as_slice());
        let last = refused.map_or(&base, |r| &r.bytes);
        let last = Change::between(last, &self.bytes);
        let each = done.iter().chain([&last]).map(Change::edits);
        let each: Option<Vec<_>> = each.collect();
        let mut edits = match each.map(|each| each.concat()) {
            Some(edits) if edits.len() < EDITS => edits,
            _ => working.edits(self.bytes.clone())?,
        };
        let origin = self.origin();
        for edit in &mut edits {
            edit.at += origin;
        }
        self.pending = edits;
        Ok(())
    }

    /// One refused change back, or on again. `false` with none there.
    fn step(&mut self, back: bool) -> Result<bool, Error> {
        let on = self.stored();
        let current =
            |r: &mut Box<Refused>| r.on == on && r.bytes == self.bytes;
        let Some(mut refused) = self.refused.take_if(current) else {
            return Ok(false);
        };
        let from = if back { &mut refused.done } else { &mut refused.undone };
        let Some(change) = from.pop() else {
            self.refused = Some(refused);
            return Ok(false);
        };
        let (was, now) = if back {
            (&change.new, &change.old)
        } else {
            (&change.old, &change.new)
        };
        let next =
            spliced(&self.bytes, change.at as u64, was.len() as u64, now);
        let moved = next.and_then(|next| {
            let base = self.working.as_ref().map(super::Working::base);
            let base = base.unwrap_or_else(|| self.bytes.clone());
            let at = change.at;
            let working = self
                .working
                .get_or_insert_with(|| super::Working::new(base, at));
            working.edit(at as u64, was.len() as u64, now.len())?;
            self.content(next)
        });
        let to = if back { &mut refused.undone } else { &mut refused.done };
        to.push(change);
        refused.bytes = self.bytes.clone();
        let clean = refused.done.is_empty();
        self.refused = Some(refused);
        moved?;
        if clean {
            self.pending.clear();
            self.working = None;
            return Ok(true);
        }
        self.compact().map(|()| true)
    }
}

impl Buffers {
    /// Room among the pending edits for `edits` more. Edits the Server
    /// has no room for go on as one: a flush on its way is not needed.
    pub(super) fn reserve_pending(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: usize,
        bytes: usize,
    ) -> Result<bool, Error> {
        if self.on(rd, |draft| !draft.over_budget(edits, bytes))? {
            return Ok(false);
        }
        match self.flushed(ctx, rd) {
            Ok(()) => {}
            Err(Error::NoSpace) => {
                self.on(rd, |draft| draft.waits() || draft.compact().is_ok())?;
            }
            Err(error) => return Err(error),
        }
        self.on(rd, |draft| draft.overflow(edits, bytes))
    }

    /// See `draft.sync`. A change that can never be is taken back alone:
    /// the refused ones before it stay.
    pub(super) fn synced(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let sent = self.flushed(ctx, rd);
        let wrong = sent == Err(Error::Invalid)
            && self.on(rd, |draft| draft.holds_refused())?;
        if !wrong && sent != Err(Error::NoSpace) {
            return sent;
        }
        let new = self.on(rd, Draft::refuse)?;
        if wrong && new {
            self.refused_step(ctx, rd, true)?;
            return sent;
        }
        if wrong {
            // An edit put right again, or more than one message carries.
            self.on(rd, Draft::compact)??;
        }
        Err(Error::NoSpace)
    }

    /// See `draft.step`.
    pub(super) fn refused_step(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        back: bool,
    ) -> Result<bool, Error> {
        if self.on(rd, |draft| draft.stale.is_some())? {
            return Err(Error::Stale);
        }
        let moved = self.on(rd, |draft| draft.step(back))??;
        if moved {
            self.syntax(rd, |syntax| syntax.retire(ctx))?;
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(moved)
    }
}

impl Buffers {
    /// See `draft.source_edits`. Only the view knows which bytes of its
    /// source an edit is.
    pub(super) fn unstored_edits(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<draft::SourceEdits, Error> {
        let (busy, revision, edits) = self.on(rd, |draft| {
            let whole = draft.working.is_some() && draft.pending.is_empty();
            let busy = draft.waits() || whole;
            draft.base().map(|tree| (busy, tree.head, draft.pending.clone()))
        })??;
        if busy {
            return Err(Error::Busy);
        }
        if edits.is_empty() {
            return Ok(draft::SourceEdits { revision, edits: Vec::new() });
        }
        let mut view = translate::Call(&mut ctx, self.handle(rd)?);
        let change = text::Many { expected: revision, edits };
        let edits = view.source_edits(change)?.into_iter().map(|edit| {
            let same = edit.len == edit.bytes.len() as u64;
            let (at, bytes) = (edit.at, edit.bytes);
            same.then_some(draft::SourceEdit { at, bytes })
        });
        let edits = edits.collect::<Option<_>>().ok_or(Error::Unsupported)?;
        Ok(draft::SourceEdits { revision, edits })
    }
}

impl Draft {
    pub(super) fn over_budget(&self, edits: usize, bytes: usize) -> bool {
        let held = self.pending.iter().map(|edit| edit.text.len());
        self.pending.len() + edits > EDITS
            || held.sum::<usize>().saturating_add(bytes) > PENDING_BYTES
    }
}

#[cfg(test)]
mod tests;
