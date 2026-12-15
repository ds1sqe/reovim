//! A forced write replaces the current head, never replays stale offsets.

use super::{
    Buffers, Calls, Draft, Error, Kind, PENDING_BYTES, Rd, Vec, Working,
    history, ops,
};
use reovim_sdk::decode;

impl Buffers {
    pub(super) fn stage_overwrite(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        let Some((over, source, generation)) =
            self.on(rd, |d| candidate(d))??
        else {
            return Ok(false);
        };
        self.saving_idle(ctx, rd)?;
        let h = self.handle(rd)?;
        let tree = history::Call(&mut ctx, h).tree()?;
        let bytes = ops::whole(ctx, h)?;
        let pointer = ops::lookup(ctx, over, "source")?;
        if decode::<Rd>(&ops::bytes(ctx, pointer)?)? != source
            || history::Call(&mut ctx, h).tree()? != tree
        {
            return Err(Error::Stale);
        }
        let framed = self.host.upgrade().ok_or(Error::Gone)?.in_frame();
        let target = self.on(rd, |d| d.bytes.clone())?;
        let mut working = Working::replacement(bytes, &target)?;
        let pending = if framed {
            Vec::new()
        } else {
            working.overflow = false;
            working.edits(target)?
        };
        if self.on(rd, |d| candidate(d))?? != Some((over, source, generation)) {
            return Err(Error::Stale);
        }
        self.clear_flush(rd)?;
        self.on(rd, |d| {
            d.replace_tree(Some(tree));
            d.pending = pending;
            d.working = Some(working);
            d.corrections = None;
            d.stale = None;
        })?;
        ctx.changed(rd, Kind::Attrib)?;
        Ok(true)
    }
}

fn candidate(draft: &Draft) -> Result<Option<(Rd, Rd, u64)>, Error> {
    if draft.stale.is_none() {
        return Ok(None);
    }
    if draft.byte_source || draft.paging.is_some() || draft.readback {
        return Err(Error::Unsupported);
    }
    let status = draft.flush_status();
    if status.pending || status.uncertain {
        return Err(Error::Busy);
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
