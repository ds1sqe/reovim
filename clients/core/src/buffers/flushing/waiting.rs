//! What is on its way, and a command that needs the answer to all of it.

use reovim_kernel_interface::{Calls, Error, Handle, Hash, Kind, Rd};

use super::{
    Buffers, Completion, Delivery, Draft, Freeze, Host, Node, Part, Stage,
    State, decode, freeze_as, pollable, predicted, result, seen, text,
};

impl Draft {
    /// The refusal of a sent edit, which no later try can mend.
    const fn refused(&self) -> Result<(), Error> {
        match self.flush_error {
            Some(error @ (Error::Invalid | Error::Denied)) => Err(error),
            _ => Ok(()),
        }
    }

    /// The flush frozen last was sent already, and is at `stage`.
    fn sent(
        &mut self,
        stage: Stage,
        receipt: Option<Completion>,
    ) -> Result<(), Error> {
        let flush = self.flush.as_mut().ok_or(Error::Invalid)?;
        (flush.stage, flush.receipt) = (stage, receipt);
        Ok(())
    }
}

/// The revision that the edits made; an older Server does not name it.
fn made(receipt: &Completion) -> Result<Option<u64>, Error> {
    match result(receipt)? {
        [] => Ok(None),
        made => decode(made).map(Some),
    }
}

impl Buffers {
    /// Whether the next turn of the poll moves an edit or a save on.
    pub(crate) fn sending(&self, now: u64) -> bool {
        self.state.borrow().nodes.iter().any(|node| {
            pollable(node).is_some()
                || matches!(node.1, Node::Save(save) if save.asks(now))
        })
    }

    /// [`Self::flushed`], and every edit answered. A server that says
    /// nothing long enough leaves some on their way: that is `Busy`.
    pub(in crate::buffers) fn all_flushed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let mut sent = self.flushed(ctx, rd);
        while matches!(sent, Ok(()) | Err(Error::NoSpace))
            && host.waits_bounded()
            && self.on(rd, |draft| draft.flush_status().pending)?
        {
            sent = self.flushed_later(ctx, rd, &host);
        }
        sent
    }

    /// Freeze edits that the server has already, or that found no room for
    /// their request. They are kept also where others have the room for
    /// frozen ones: one batch, as nothing is sent behind it.
    fn freeze_batch(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let State { nodes, frozen_credit, .. } = &mut *state;
        let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
            return Err(Error::Invalid);
        };
        freeze_as(draft, frozen_credit, false)?;
        drop(state);
        ctx.changed(rd, Kind::Attrib)
    }

    /// What the server answers to `many`. `None` where it fell silent on
    /// them: they are on their way then, as any flush of a frame.
    pub(in crate::buffers) fn answered(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        host: &Host,
        (api, h, many): (Hash, Handle, text::Many),
    ) -> Result<Option<Result<Option<u64>, Error>>, Error> {
        // They go now, whether or not they waited for room.
        self.on(rd, |draft| draft.freeze = Freeze::Idle)?;
        if !host.waits_bounded() {
            return Ok(Some(seen::sent(ctx, h, api, many)));
        }
        let id = match host.draft_request(seen::many(h, api, &many)) {
            // No room for the request now: a later turn sends it.
            Err(Error::Busy) => {
                return self.freeze_batch(ctx, rd).map(|()| None);
            }
            id => id?,
        };
        let taken = host.awaited(|| host.draft_completion(id));
        let Some(receipt) = taken else {
            self.freeze_batch(ctx, rd)?;
            self.on(rd, |draft| draft.sent(Stage::Waiting(id), None))??;
            return Ok(None);
        };
        if receipt.delivery == Delivery::Uncertain {
            self.freeze_batch(ctx, rd)?;
            let unsure = Stage::Uncertain;
            self.on(rd, |draft| draft.sent(unsure, Some(receipt)))??;
            return Ok(None);
        }
        Ok(Some(made(&receipt)))
    }

    /// The prediction, kept, under the revision `made` by the server.
    pub(in crate::buffers) fn landed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        made: Option<u64>,
    ) -> Result<(), Error> {
        if self.on(rd, |draft| draft.readback)? {
            return match self.canonical(ctx, rd) {
                Err(Error::Busy) => self.reads_back_later(ctx, rd, made),
                read => read.and_then(|()| self.on(rd, Draft::stored_refused)),
            };
        }
        self.on(rd, |draft| {
            draft.tree = Some(predicted::landed(draft.tree()?, made)?);
            draft.pending.clear();
            draft.working = None;
            draft.stored_refused();
            Ok(())
        })?
    }

    /// The server has the edits, as the revision `made`, and fell silent
    /// before it told what it wrote anew: later turns ask for that.
    fn reads_back_later(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        made: Option<u64>,
    ) -> Result<(), Error> {
        self.freeze_batch(ctx, rd)?;
        self.on(rd, |draft| {
            let flush = draft.flush.as_mut().ok_or(Error::Invalid)?;
            flush.numbered(made.unwrap_or_else(|| flush.step_head()))?;
            flush.resolved = true;
            flush.part = Part::Corrections;
            draft.sent(Stage::Submit, None)
        })?
    }

    fn flushed_later(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        host: &Host,
    ) -> Result<(), Error> {
        if !host.waited_turn() {
            return Err(Error::Busy);
        }
        self.on(rd, |draft| draft.refused())??;
        self.flushed(ctx, rd)
    }
}
