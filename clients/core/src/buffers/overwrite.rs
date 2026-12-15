//! A forced write replaces the current head, never replays stale offsets.

use super::{
    Buffers, Calls, Draft, Error, Handle, Kind, PENDING_BYTES, Rc, Rd, String,
    Vec, Working, history, ops,
};
use reovim_sdk::decode;

#[derive(Clone, Copy)]
pub(super) struct Eligibility {
    draft: Rd,
    cursor: u64,
    valid: bool,
}

fn live_text(ctx: &dyn Calls, h: Handle) -> Result<String, Error> {
    String::from_utf8(ops::whole(ctx, h)?).map_err(|_| Error::Invalid)
}

impl Buffers {
    /// Advice follows already polled events. An explicit replacement
    /// always checks the live bytes again, independently of this entry.
    pub(super) fn check_live_text(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        use reovim_kernel_interface::Op;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let (h, over) = self.on(rd, |d| (d.h, d.over))?;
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
        let valid = match live_text(ctx, h) {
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
        fix_eol: bool,
    ) -> Result<bool, Error> {
        let Some((over, source, generation)) =
            self.on(rd, |d| candidate(d))??
        else {
            return Ok(false);
        };
        self.saving_idle(ctx, rd)?;
        let h = self.handle(rd)?;
        let tree = history::Call(&mut ctx, h).tree()?;
        let bytes = live_text(ctx, h)?;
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
        let append = fix_eol && !target.is_empty() && !target.ends_with(b"\n");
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
        if self.on(rd, |d| candidate(d))?? != Some((over, source, generation)) {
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

pub(super) fn candidate(draft: &Draft) -> Result<Option<(Rd, Rd, u64)>, Error> {
    if matches!(draft.stale, None | Some(super::Conflict::Behind)) {
        return Ok(None);
    }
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
    Ok(Some((draft.over, source, draft.generation)))
}

#[cfg(test)]
#[test]
fn refusal_preserves_the_stale_image() {
    use super::{Conflict, Freeze, Rc, history_turn};
    let tree = history::Tree { head: 2, published: 1, nodes: Vec::new() };
    let mut draft = history_turn::tests::candidate(tree);
    draft.stale = Some(Conflict::Concurrent);
    draft.source = Some(Rd(3));
    assert_eq!(candidate(&draft), Err(Error::Unsupported));
    draft.readback = false;
    draft.freeze = Freeze::Waiting;
    assert_eq!(candidate(&draft), Err(Error::Busy));
    draft.freeze = Freeze::Idle;
    assert_eq!(candidate(&draft), Ok(Some((Rd(1), Rd(3), 7))));
    draft.bytes = Rc::new(alloc::vec![b'x'; PENDING_BYTES + 1]);
    let bytes = draft.bytes.clone();
    assert_eq!(candidate(&draft), Err(Error::NoSpace));
    assert!(Rc::ptr_eq(&bytes, &draft.bytes));
    assert!(draft.stale.is_some());
}

#[cfg(test)]
mod tests;
