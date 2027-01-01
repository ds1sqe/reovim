//! A forced write replaces the current head, never replays stale offsets.

use super::reading::{PIECE, Source, rest};
use super::{
    Buffers, Calls, Conflict, Draft, Error, Handle, Kind, PENDING_BYTES, Rc,
    Rd, String, Vec, Working, history, ops,
};
use reovim_sdk::decode;

#[derive(Clone, Copy)]
pub(super) struct Eligibility {
    draft: Rd,
    cursor: u64,
    valid: bool,
}

/// The shared text as it is now. Where another Client types, pieces of two
/// revisions can cut a letter in half: `raw` bytes are then read again, of
/// one revision. `Busy` where that Client never rests.
fn live_text(ctx: &dyn Calls, h: Handle, raw: bool) -> Result<String, Error> {
    let mut text = Vec::new();
    rest(ctx, h, &mut text)?;
    let pieces = text.len() >= PIECE as usize;
    if raw && pieces && core::str::from_utf8(&text).is_err() {
        let source = Source { h, sized: false, versioned: true, raw };
        let taken = source.taken(ctx, || Ok(None))?;
        if taken.behind.is_some() {
            return Err(Error::Busy);
        }
        text = taken.bytes;
    }
    String::from_utf8(text).map_err(|_| Error::Invalid)
}

impl Draft {
    /// Whether an edit stays here, as the shared text went on without
    /// this one. A forced save writes the text with it, as it is shown.
    pub(super) fn keeps_unsent(&mut self) -> bool {
        if self.stale == Some(Conflict::Behind) {
            self.stale = Some(Conflict::Concurrent);
        }
        self.stale.is_some()
    }
}

impl Buffers {
    /// What a forced save replaces the shared text for: a refused edit,
    /// or a shown text that the shared one has gone on from.
    pub(super) fn overwrites(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<Option<(Rd, Rd, u64)>, Error> {
        let (h, head) = self.on(rd, |d| {
            let quiet =
                d.stale.is_none() && !d.local_changes() && d.command.is_none();
            (d.h, d.tree.as_ref().filter(|_| quiet).map(|tree| tree.head))
        })?;
        if let Some(head) = head {
            let now = history::Call(&mut ctx, h).current()?;
            let behind = (now.head != head).then_some(Conflict::Behind);
            return self.on(rd, |d| candidate(d, behind))?;
        }
        self.on(rd, |d| candidate(d, d.stale))?
    }

    /// Advice follows already polled events. An explicit replacement
    /// always checks the live bytes again, independently of this entry.
    pub(super) fn check_live_text(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        use reovim_kernel_interface::Op;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let (h, over, raw) = self.on(rd, |d| (d.h, d.over, d.raw))?;
        let cached = self.state.borrow().eligibility.filter(|e| e.draft == rd);
        if cached.is_none() {
            ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        }
        let (events, cursor) =
            host.polled(cached.map_or(u64::MAX, |e| e.cursor));
        if let Some(entry) = cached
            && !events.iter().any(|e| e.rd == over || e.kind == Kind::Overflow)
        {
            self.state.borrow_mut().eligibility =
                Some(Eligibility { cursor, ..entry });
            return entry.valid.then_some(()).ok_or(Error::Invalid);
        }
        let valid = match live_text(ctx, h, raw) {
            Ok(_) => true,
            Err(Error::Invalid) => false,
            Err(error) => return Err(error),
        };
        self.state.borrow_mut().eligibility =
            Some(Eligibility { draft: rd, cursor, valid });
        valid.then_some(()).ok_or(Error::Invalid)
    }

    pub(super) fn stage_overwrite(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        asked: &reovim_client_api::outside::Over,
    ) -> Result<bool, Error> {
        let Some((over, source, generation)) = self.overwrites(ctx, rd)? else {
            return Ok(false);
        };
        self.saving_idle(ctx, rd)?;
        let h = self.handle(rd)?;
        let tree = history::Call(&mut ctx, h).tree()?;
        if tree.head != asked.head {
            return Err(Error::Stale);
        }
        let bytes = live_text(ctx, h, self.on(rd, |d| d.raw)?)?;
        let pointer = ops::lookup(ctx, over, "source")?;
        if decode::<Rd>(&ops::bytes(ctx, pointer)?)? != source
            || history::Call(&mut ctx, h).tree()? != tree
        {
            return Err(Error::Stale);
        }
        let framed = self.host.upgrade().ok_or(Error::Gone)?.in_frame();
        let mut target = self.on(rd, |d| d.bytes.clone())?;
        // A later edit at the pending limit would flush the replacement
        // first and leave the newline in its own undo step.
        let append =
            asked.fix_eol && !target.is_empty() && !target.ends_with(b"\n");
        let next =
            generation.checked_add(u64::from(append)).ok_or(Error::NoSpace)?;
        if append {
            target = Rc::new([target.as_slice(), b"\n"].concat());
        }
        let mut working = Working::replacement(bytes, &target);
        let pending = if framed {
            Vec::new()
        } else {
            working.overflow = false;
            working.edits(target.clone())?
        };
        if self.overwrites(ctx, rd)? != Some((over, source, generation)) {
            return Err(Error::Stale);
        }
        self.clear_flush(rd)?;
        self.on(rd, |d| {
            d.replace_tree(Some(tree));
            d.generation = next;
            d.bytes = target;
            d.pending = pending;
            d.working = Some(working);
            d.corrections = None;
            d.stale = None;
        })?;
        ctx.changed(rd, if append { Kind::Modify } else { Kind::Attrib })?;
        Ok(true)
    }
}

fn candidate(
    draft: &Draft,
    conflict: Option<Conflict>,
) -> Result<Option<(Rd, Rd, u64)>, Error> {
    let Some(conflict) = conflict else { return Ok(None) };
    if conflict == Conflict::Torn {
        return Err(Error::Unsupported);
    }
    match replacement(draft) {
        // Nothing typed here is at stake: the reload is all there is to say.
        Err(Error::Unsupported | Error::Invalid | Error::NoSpace)
            if conflict == Conflict::Behind =>
        {
            Ok(None)
        }
        other => other.map(Some),
    }
}

/// The draft as a text that can stand for the shared one, or why not.
fn replacement(draft: &Draft) -> Result<(Rd, Rd, u64), Error> {
    if draft.byte_source || draft.paging.is_some() || draft.readback {
        return Err(Error::Unsupported);
    }
    let status = draft.flush_status();
    if status.pending || status.uncertain {
        return Err(Error::Busy);
    }
    if core::str::from_utf8(&draft.bytes).is_err() {
        return Err(Error::Invalid);
    }
    if draft.bytes.len() > PENDING_BYTES {
        return Err(Error::NoSpace);
    }
    let source = draft.source.ok_or(Error::Unsupported)?;
    Ok((draft.over, source, draft.generation))
}

#[cfg(test)]
#[test]
fn refusal_preserves_the_stale_image() {
    use super::{Freeze, history_turn};
    let tree = history::Tree { head: 2, published: 1, nodes: Vec::new() };
    let mut draft = history_turn::tests::candidate(tree);
    draft.stale = Some(Conflict::Concurrent);
    draft.source = Some(Rd(3));
    assert_eq!(candidate(&draft, draft.stale), Err(Error::Unsupported));
    draft.readback = false;
    draft.freeze = Freeze::Waiting;
    assert_eq!(candidate(&draft, draft.stale), Err(Error::Busy));
    draft.freeze = Freeze::Idle;
    assert_eq!(candidate(&draft, draft.stale), Ok(Some((Rd(1), Rd(3), 7))));
    draft.bytes = Rc::new(alloc::vec![b'x'; PENDING_BYTES + 1]);
    let bytes = draft.bytes.clone();
    assert_eq!(candidate(&draft, draft.stale), Err(Error::NoSpace));
    assert!(Rc::ptr_eq(&bytes, &draft.bytes));
    assert!(draft.stale.is_some());
}

#[cfg(test)]
mod tests;
