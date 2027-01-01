//! Save capture precedes later draft writes; every remote step is owned.

use super::{
    Box, Buffers, Calls, Check, Error, Flags, Handle, Kind, Node, Rd, Rights,
    Save, String, Vec, decode, encode, publish,
};
use crate::buffers::syntax::Discovery;
use crate::host::refused;
use crate::{Completion, Host, RequestId};
use core::ops::Bound::{Excluded, Unbounded};
use reovim_kernel_interface::{Op, Out};
use reovim_text_api::{SAVE_RETRY, write_guard};

/// Nanoseconds between two looks at a running job: one frame.
const LOOK: u64 = 16_000_000;

#[derive(Clone, Copy)]
enum Stage {
    Flush,
    Capture,
    Open,
    Read,
    Published,
    Adopt,
    Syntax,
    Close,
    Done,
    Unavailable,
}

pub(super) struct Turn {
    generation: u64,
    check: Check,
    revision: u64,
    stage: Stage,
    /// Cancelled while the server had the request to capture.
    stopped: bool,
    /// The Client's clock before which the server is not asked again.
    due: u64,
    request: Option<RequestId>,
    remote: Option<Rd>,
    h: Option<Handle>,
    status: Option<publish::Status>,
    syntax: Option<Discovery>,
    tree: Option<reovim_text_api::history::Tree>,
}

impl Turn {
    /// The method of `write_guard` for this save, and its input.
    fn guard(&self) -> (u16, Vec<u8>) {
        let expected = self.revision;
        match self.check {
            Check::Told(told) => {
                (2, encode(&write_guard::Over { expected, told }))
            }
            _ => (0, encode(&expected)),
        }
    }

    // Before capture the write is ours to stop. The flush belongs to
    // the draft and still has to deliver its edit.
    pub(super) fn cancel(&mut self) -> Result<Option<Rd>, Error> {
        if self.request.is_some() {
            self.stopped = matches!(self.stage, Stage::Capture);
            return Err(Error::Busy);
        }
        if matches!(self.stage, Stage::Flush | Stage::Capture) {
            self.stage = Stage::Done;
            return Ok(None);
        }
        self.remote.map(Some).ok_or(Error::Busy)
    }

    pub(super) const fn remote(&self) -> Option<Rd> {
        self.remote
    }

    const fn close(&mut self) {
        self.stage = if self.h.is_some() {
            Stage::Close
        } else if self.remote.is_some() {
            Stage::Open
        } else {
            Stage::Done
        };
    }

    const fn opened(&mut self, out: &Out) -> Result<(), Error> {
        let Out::Handle(h) = out else { return Err(Error::Invalid) };
        self.h = Some(*h);
        self.stage = Stage::Read;
        Ok(())
    }

    fn closed(&mut self, out: &Out) -> Result<(), Error> {
        if *out != Out::Unit {
            return Err(Error::Invalid);
        }
        self.h = None;
        self.remote = None;
        self.stage = Stage::Done;
        Ok(())
    }

    const fn new(generation: u64, check: Check) -> Self {
        Self {
            generation,
            check,
            revision: 0,
            stage: Stage::Flush,
            stopped: false,
            due: 0,
            request: None,
            remote: None,
            h: None,
            status: None,
            syntax: None,
            tree: None,
        }
    }

    const fn holds(&self, generation: u64) -> bool {
        generation > self.generation
            && matches!(self.stage, Stage::Flush | Stage::Capture)
    }

    const fn pollable(&self, closed: bool) -> bool {
        !matches!(self.stage, Stage::Unavailable)
            && (!matches!(self.stage, Stage::Done) || closed)
    }
}

impl Save {
    /// Whether the next turn moves this save on.
    pub(in crate::buffers) fn asks(&self, now: u64) -> bool {
        let turn = self.turn.as_ref();
        turn.is_some_and(|turn| turn.pollable(self.closed) && now >= turn.due)
    }
}

impl Buffers {
    pub(super) fn own_save(&self, rd: Rd) {
        if !self.host.upgrade().is_some_and(|host| host.in_frame()) {
            return;
        }
        let mut state = self.state.borrow_mut();
        let Some(Node::Save(save)) = state.nodes.get_mut(&rd) else { return };
        let Some((remote, h)) = save.held.take() else { return };
        let mut turn = Turn::new(0, Check::No);
        turn.revision = save.status.revision;
        turn.remote = Some(remote);
        turn.h = Some(h);
        turn.stage = if save.status.done { Stage::Done } else { Stage::Read };
        save.turn = Some(Box::new(turn));
    }

    /// Ask the server for the job now. A server that says nothing for too
    /// long has the request, and the turns of the poll take its answer.
    pub(super) fn capture_followed(
        &self,
        ctx: &dyn Calls,
        (draft, target): (Rd, Option<Rd>),
        revision: u64,
        check: Check,
    ) -> Result<Rd, Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if !host.speaks() {
            return Err(Error::Busy);
        }
        let generation = self.on(draft, |draft| draft.generation)?;
        let mut turn = Box::new(Turn::new(generation, check));
        (turn.revision, turn.stage) = (revision, Stage::Capture);
        let op = self.save_operation(draft, target, &turn)?;
        let id = match host.draft_request(op) {
            Err(Error::Busy) => {
                return self.start_owned_save(ctx, draft, target, check);
            }
            asked => asked?,
        };
        let job = self.owned_job(ctx, draft, target)?;
        let mut taken = Ok(());
        match host.awaited(|| host.draft_completion(id)) {
            Some(receipt) => {
                taken = self.accept_save_reply(ctx, job, &mut turn, receipt);
            }
            None => turn.request = Some(id),
        }
        if taken.is_err() || matches!(turn.stage, Stage::Done) {
            self.state.borrow_mut().nodes.remove(&job);
            ctx.unregister(job)?;
            return taken.map(|()| Rd::NONE);
        }
        self.return_save_turn(ctx, job, turn, false);
        Ok(job)
    }

    pub(super) fn start_owned_save(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        target: Option<Rd>,
        check: Check,
    ) -> Result<Rd, Error> {
        self.freeze_owned(ctx, draft)?;
        let generation = self.on(draft, |draft| draft.generation)?;
        let job = self.owned_job(ctx, draft, target)?;
        let turn = Box::new(Turn::new(generation, check));
        self.return_save_turn(ctx, job, turn, false);
        Ok(job)
    }

    /// A save that the server has not captured yet.
    fn owned_job(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        target: Option<Rd>,
    ) -> Result<Rd, Error> {
        let job = self.save_job(ctx)?;
        if let Err(error) = ctx.report(job, Flags::READ, &[]) {
            let _ = ctx.unregister(job);
            return Err(error);
        }
        let (status, turn) = (running(0), None);
        let save =
            Save { draft, target, held: None, status, turn, closed: false };
        self.state.borrow_mut().nodes.insert(job, Node::Save(save));
        Ok(job)
    }

    pub(in crate::buffers) fn save_holds(
        &self,
        draft: Rd,
        generation: u64,
    ) -> bool {
        self.state.borrow().nodes.values().any(|node| match node {
            Node::Save(save) if save.draft == draft && !save.closed => {
                save.turn.as_ref().is_some_and(|turn| turn.holds(generation))
            }
            _ => false,
        })
    }

    pub(in crate::buffers) fn poll_owned_save(&self, ctx: &dyn Calls) {
        let Some(rd) = self.next_owned_save() else { return };
        let turn = match self.state.borrow_mut().nodes.get_mut(&rd) {
            Some(Node::Save(save)) => save.turn.take(),
            _ => None,
        };
        let Some(mut turn) = turn else { return };
        let outcome = self.advance_save(ctx, rd, &mut turn);
        if let Err(error) = outcome {
            self.fail_owned_save(rd, error);
            turn.stage = Stage::Done;
        }
        self.return_save_turn(ctx, rd, turn, !matches!(outcome, Ok(false)));
    }

    fn next_owned_save(&self) -> Option<Rd> {
        let mut state = self.state.borrow_mut();
        let after = state.save_cursor.map_or(Unbounded, Excluded);
        let next = state
            .nodes
            .range((after, Unbounded))
            .find_map(pollable)
            .or_else(|| state.nodes.iter().find_map(pollable))?;
        state.save_cursor = Some(next);
        Some(next)
    }

    fn return_save_turn(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: Box<Turn>,
        changed: bool,
    ) {
        let mut state = self.state.borrow_mut();
        let Some(Node::Save(save)) = state.nodes.get_mut(&rd) else { return };
        let closed = save.closed;
        if closed
            && matches!(turn.stage, Stage::Done)
            && turn.h.is_none()
            && turn.remote.is_none()
        {
            state.nodes.remove(&rd);
            return;
        }
        save.turn = Some(turn);
        drop(state);
        if changed && !closed {
            let _ = ctx.changed(rd, Kind::Modify);
        }
    }

    fn advance_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
    ) -> Result<bool, Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if let Some(id) = turn.request {
            return self.save_received(ctx, rd, turn, &host, id);
        }
        let (draft, target, closed) = self.save_subject(rd)?;
        if closed {
            turn.close();
        }
        let asks = closed || host.now() >= turn.due;
        if !asks || matches!(turn.stage, Stage::Done | Stage::Unavailable) {
            return Ok(false);
        }
        if matches!(turn.stage, Stage::Flush) {
            return self.capture_saved_revision(draft, turn);
        }
        let op = self.save_operation(draft, target, turn)?;
        match host.draft_request(op) {
            Ok(id) => {
                turn.request = Some(id);
                Ok(true)
            }
            Err(Error::Busy) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn save_subject(&self, rd: Rd) -> Result<(Rd, Option<Rd>, bool), Error> {
        match self.state.borrow().nodes.get(&rd) {
            Some(Node::Save(save)) => {
                Ok((save.draft, save.target, save.closed))
            }
            _ => Err(Error::Gone),
        }
    }

    fn capture_saved_revision(
        &self,
        draft: Rd,
        turn: &mut Turn,
    ) -> Result<bool, Error> {
        // An undo or redo on its way still moves the head.
        if self.on(draft, |draft| draft.command.is_some())? {
            return Ok(false);
        }
        let Some(revision) = self.save_head(draft, turn.generation)? else {
            return Ok(false);
        };
        turn.revision = revision;
        turn.stage = Stage::Capture;
        Ok(true)
    }

    fn save_operation(
        &self,
        draft: Rd,
        target: Option<Rd>,
        turn: &Turn,
    ) -> Result<Op, Error> {
        match turn.stage {
            Stage::Capture
                if target.is_none() && !matches!(turn.check, Check::No) =>
            {
                let (method, input) = turn.guard();
                Ok(Op::Call {
                    h: self.handle(draft)?,
                    api: write_guard::hash(),
                    method,
                    input,
                })
            }
            Stage::Capture => Ok(Op::Call {
                h: self.handle(draft)?,
                api: publish::hash(),
                method: if target.is_some() { 3 } else { 2 },
                input: target.map_or_else(
                    || encode(&turn.revision),
                    |target| {
                        encode(&publish::SaveAs {
                            expected: turn.revision,
                            target,
                            guarded: matches!(turn.check, Check::Source),
                        })
                    },
                ),
            }),
            Stage::Open => Ok(Op::Open {
                rd: turn.remote.ok_or(Error::Invalid)?,
                rights: Rights::READ,
            }),
            Stage::Read => Ok(Op::Read {
                h: turn.h.ok_or(Error::Invalid)?,
                at: 0,
                len: reovim_text_api::SAVE_STATUS_BYTES,
            }),
            Stage::Published => Ok(Op::Call {
                h: self.handle(draft)?,
                api: reovim_text_api::history::hash(),
                method: 0,
                input: alloc::vec::Vec::new(),
            }),
            Stage::Adopt => Ok(Op::Lookup {
                rd: self.on(draft, |draft| draft.over)?,
                name: String::from("source"),
            }),
            Stage::Syntax => {
                turn.syntax.as_ref().ok_or(Error::Invalid)?.operation()
            }
            Stage::Close => Ok(Op::Close { h: turn.h.ok_or(Error::Invalid)? }),
            _ => Err(Error::Invalid),
        }
    }

    fn save_received(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        host: &Host,
        id: RequestId,
    ) -> Result<bool, Error> {
        let Some(receipt) = host.draft_completion(id) else { return Ok(false) };
        turn.request = None;
        if host.draft_unavailable() {
            turn.stage = Stage::Unavailable;
            return Ok(true);
        }
        self.accept_save_reply(ctx, rd, turn, receipt)?;
        Ok(true)
    }

    fn accept_save_reply(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        receipt: Completion,
    ) -> Result<(), Error> {
        if receipt.result == Err(crate::Fault::Kernel(Error::Busy)) {
            self.pause(turn, SAVE_RETRY);
            return self.save_deferred(ctx, rd, turn);
        }
        let result = receipt.result.map_err(|fault| refused(&fault));
        if matches!(turn.stage, Stage::Close)
            && matches!(result, Err(Error::Gone | Error::Invalid))
        {
            return turn.closed(&Out::Unit);
        }
        if matches!(turn.stage, Stage::Open)
            && self.save_subject(rd)?.2
            && matches!(result, Err(Error::Gone | Error::Invalid))
        {
            return turn.closed(&Out::Unit);
        }
        if matches!(turn.stage, Stage::Syntax) {
            return self.save_syntax_received(ctx, rd, turn, result);
        }
        if matches!(turn.stage, Stage::Adopt)
            && matches!(result, Err(Error::Invalid | Error::Gone))
        {
            return self.finish_owned_adoption(ctx, rd, turn);
        }
        let out = result?;
        match turn.stage {
            Stage::Capture => {
                self.save_captured(ctx, rd, turn, decode(value(&out)?)?)?;
            }
            Stage::Open => turn.opened(&out)?,
            Stage::Read => self.save_status_received(ctx, rd, turn, &out)?,
            Stage::Published => {
                self.save_published_received(ctx, rd, turn, &out)?;
            }
            Stage::Adopt => self.save_adoption_received(rd, turn, &out)?,
            Stage::Close => turn.closed(&out)?,
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }

    /// Leave the link to the Client's other requests for `time`.
    fn pause(&self, turn: &mut Turn, time: u64) {
        turn.due = self
            .host
            .upgrade()
            .map_or(0, |host| host.now().saturating_add(time));
    }

    /// The server did not take the step now, so it is asked again. The
    /// head can move before it captures one, so that is looked up again.
    fn save_deferred(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
    ) -> Result<(), Error> {
        if !matches!(turn.stage, Stage::Capture) {
            return Ok(());
        }
        turn.stage = Stage::Flush;
        if !turn.stopped {
            return Ok(());
        }
        turn.stage = Stage::Done;
        let error = reovim_text_api::SAVE_CANCELLED;
        self.save_finished(ctx, rd, uncaptured(error, 0))
    }

    fn save_captured(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        job: Rd,
    ) -> Result<(), Error> {
        if job == Rd::NONE {
            turn.stage = Stage::Done;
            let error = reovim_text_api::SOURCE_CHANGED;
            let status = uncaptured(error, turn.revision);
            return self.save_finished(ctx, rd, status);
        }
        self.capture_observed(rd, turn.revision)?;
        turn.remote = Some(job);
        turn.stage = Stage::Open;
        Ok(())
    }

    fn save_status_received(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        out: &Out,
    ) -> Result<(), Error> {
        let status: publish::Status = decode(value(out)?)?;
        if status.revision != turn.revision {
            return Err(Error::Invalid);
        }
        if !status.done {
            self.pause(turn, LOOK);
            return Ok(());
        }
        let (_, _, closed) = self.save_subject(rd)?;
        if closed {
            turn.close();
            return Ok(());
        }
        if status.error.is_empty() {
            turn.status = Some(status);
            turn.stage = Stage::Published;
            return Ok(());
        }
        self.finish_save(ctx, rd, status)?;
        turn.stage = Stage::Done;
        Ok(())
    }

    fn save_published_received(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        out: &Out,
    ) -> Result<(), Error> {
        let tree: reovim_text_api::history::Tree = decode(value(out)?)?;
        let (draft, target, closed) = self.save_subject(rd)?;
        if closed {
            turn.close();
            return Ok(());
        }
        let source = self.on(draft, |draft| draft.source)?;
        if target.is_none() || target == source {
            self.on(draft, |draft| draft.published_tree(&tree))??;
            ctx.changed(draft, Kind::Modify)?;
        }
        turn.tree = Some(tree);
        if source.is_none() && target.is_some() {
            turn.stage = Stage::Adopt;
            return Ok(());
        }
        self.finish_owned_adoption(ctx, rd, turn)
    }

    fn save_adoption_received(
        &self,
        rd: Rd,
        turn: &mut Turn,
        out: &Out,
    ) -> Result<(), Error> {
        if !matches!(out, Out::Rd(_)) {
            return Err(Error::Invalid);
        }
        let (draft, target, _) = self.save_subject(rd)?;
        let (over, h) = self.on(draft, |draft| (draft.over, draft.h))?;
        turn.syntax =
            Some(Discovery::new(target.ok_or(Error::Invalid)?, over, h));
        turn.stage = Stage::Syntax;
        Ok(())
    }

    fn save_syntax_received(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
        result: Result<Out, Error>,
    ) -> Result<(), Error> {
        if !turn.syntax.as_mut().ok_or(Error::Invalid)?.received(result)? {
            return Ok(());
        }
        let discovery = turn.syntax.take().ok_or(Error::Invalid)?;
        let (draft, target, closed) = self.save_subject(rd)?;
        if !closed {
            let tree = turn.tree.as_ref().ok_or(Error::Invalid)?;
            let syntax = discovery.finish(ctx, &self.notices)?;
            self.adopted_with(
                ctx,
                draft,
                target.ok_or(Error::Invalid)?,
                tree.published,
                syntax,
            )?;
            self.on(draft, |draft| draft.published_tree(tree))??;
        }
        self.finish_owned_adoption(ctx, rd, turn)
    }

    fn finish_owned_adoption(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        turn: &mut Turn,
    ) -> Result<(), Error> {
        let status = turn.status.take().ok_or(Error::Invalid)?;
        turn.stage = Stage::Done;
        if !self.save_subject(rd)?.2 {
            self.save_finished(ctx, rd, status)?;
        }
        Ok(())
    }

    fn capture_observed(&self, rd: Rd, revision: u64) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let Some(Node::Save(save)) = state.nodes.get_mut(&rd) else {
            return Err(Error::Gone);
        };
        save.status.revision = revision;
        Ok(())
    }

    fn fail_owned_save(&self, rd: Rd, error: Error) {
        if let Some(Node::Save(save)) =
            self.state.borrow_mut().nodes.get_mut(&rd)
        {
            save.status.done = true;
            save.status.error = alloc::format!("{error:?}");
        }
    }

    pub(super) fn close_owned_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        self.own_save(rd);
        let mut state = self.state.borrow_mut();
        let Some(Node::Save(save)) = state.nodes.get_mut(&rd) else {
            return Ok(false);
        };
        if save.held.is_some() {
            return Ok(false);
        }
        // Its reader has closed it. It is here until the server hears that.
        if save.closed {
            return Ok(true);
        }
        save.closed = true;
        drop(state);
        ctx.unregister(rd)?;
        Ok(true)
    }
}

pub(super) const fn running(revision: u64) -> publish::Status {
    publish::Status {
        directory: String::new(),
        partial: String::new(),
        done: false,
        error: String::new(),
        revision,
    }
}

/// The end of a save of which the server has no job.
fn uncaptured(error: &str, revision: u64) -> publish::Status {
    publish::Status {
        directory: String::new(),
        partial: String::new(),
        done: true,
        error: error.into(),
        revision,
    }
}

fn pollable((rd, node): (&Rd, &Node)) -> Option<Rd> {
    let Node::Save(save) = node else { return None };
    save.turn
        .as_ref()
        .is_some_and(|turn| turn.pollable(save.closed))
        .then_some(*rd)
}

fn value(out: &Out) -> Result<&[u8], Error> {
    if let Out::Bytes(bytes) = out { Ok(bytes) } else { Err(Error::Invalid) }
}
