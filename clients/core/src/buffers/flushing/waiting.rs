//! What is on its way, and a command that needs the answer to all of it.

use reovim_kernel_interface::{Calls, Error, Handle, Hash, Rd};

use super::{
    Buffers, Completion, Delivery, Draft, Freeze, Host, Node, Stage, decode,
    pollable, predicted, result, seen, text,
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

    /// What the server answers to `many`. `None` where it fell silent on
    /// them: they are on their way then, as any flush of a frame.
    pub(in crate::buffers) fn answered(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        host: &Host,
        (api, h, many): (Hash, Handle, text::Many),
    ) -> Result<Option<Result<Option<u64>, Error>>, Error> {
        if !host.waits_bounded() {
            return Ok(Some(seen::sent(ctx, h, api, many)));
        }
        let id = match host.draft_request(seen::many(h, api, &many)) {
            // No room for the request now: a later turn sends it.
            Err(Error::Busy) => {
                return self.freeze_owned(ctx, rd).map(|()| None);
            }
            id => id?,
        };
        let (mut receipt, mut left) = (None, false);
        while receipt.is_none() && !left {
            host.wait_turn();
            receipt = host.draft_completion(id);
            left = receipt.is_none()
                && !host.answers()
                && self.freeze_owned(ctx, rd).is_ok();
        }
        let Some(receipt) = receipt else {
            self.on(rd, |draft| draft.sent(Stage::Waiting(id), None))??;
            return Ok(None);
        };
        if receipt.delivery == Delivery::Uncertain {
            self.freeze_owned(ctx, rd)?;
            let unsure = Stage::Uncertain;
            self.on(rd, |draft| draft.sent(unsure, Some(receipt)))??;
            return Ok(None);
        }
        // Room for a flush was asked for in vain meanwhile.
        self.on(rd, |draft| draft.freeze = Freeze::Idle)?;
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
            self.canonical(ctx, rd)?;
            return self.on(rd, Draft::stored_refused);
        }
        self.on(rd, |draft| {
            draft.tree = Some(predicted::landed(draft.tree()?, made)?);
            draft.pending.clear();
            draft.working = None;
            draft.stored_refused();
            Ok(())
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
