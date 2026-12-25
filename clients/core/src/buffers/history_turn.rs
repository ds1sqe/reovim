//! Draft history reads and moves. Undo and redo stage a snapshot that
//! the Client installs when it collects the reply.

use super::{
    Box, Buffers, Calls, Draft, Error, Hash, Node, Rd, String, Vec, drafted,
    history, seen,
};
use crate::{Completion, Delivery, Fault, Host, RequestId};
use reovim_kernel_interface::{Kind, Op, Out, Reply, Token};
use reovim_sdk::{decode, encode, ops};
use reovim_text_api::SEVERAL;

const COMMANDS: usize = 16;
const PASSED: &str = "several changes in one step: \
                      the steps between were dropped for room";
mod projection;
use super::reading::{SPOILT, TRIES};
use projection::Projection;

impl history::Api for Buffers {
    fn tree(&self, _: &dyn Calls, rd: Rd) -> Result<history::Tree, Error> {
        #[cfg(feature = "test-counters")]
        self.tree_reads.set(self.tree_reads.get() + 1);
        self.on(rd, |draft| draft.tree())?
    }

    fn current(
        &self,
        _: &dyn Calls,
        rd: Rd,
    ) -> Result<history::Current, Error> {
        self.on(rd, |draft| {
            Ok(history::Current {
                head: draft.revision()?,
                published: draft.base()?.published,
            })
        })?
    }

    /// `Unsupported`: what walks a history by revision is an undo tree
    /// over the server Buffer, which a caller reaches through `over`.
    fn goto(&self, _: &dyn Calls, rd: Rd, _: u64) -> Result<(), Error> {
        self.writable(rd)?;
        Err(Error::Unsupported)
    }

    fn undo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.walked(ctx, rd, true)
    }

    fn redo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.walked(ctx, rd, false)
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Flush,
    Watch,
    Move,
    Baseline,
    Tree,
    Projection,
    Read,
    Fence,
    ProjectionFence,
    Events,
    Unavailable,
    Ready(Result<(), Error>),
    Posted(Result<(), Error>),
}

pub(super) struct Command {
    token: Token,
    method: u16,
    generation: u64,
    stage: Stage,
    request: Option<RequestId>,
    bytes: Vec<u8>,
    projection: Projection,
    edits: Hash,
    /// The head the draft shows, from which the Buffer may move.
    shown: u64,
    tree: Option<history::Tree>,
    cursor: u64,
    /// How often the text was read, and how much of it for nothing, as
    /// another Client edited meanwhile.
    tries: usize,
    spoilt: usize,
    uncertain: bool,
    error: Option<Error>,
}

impl Command {
    fn operation(&self, h: super::Handle) -> Result<Op, Error> {
        match self.stage {
            Stage::Watch => Ok(Op::Watch { h, on: true }),
            Stage::Move => {
                let back = self.method == 2;
                Ok(seen::step(h, self.edits, self.shown, back))
            }
            Stage::Baseline | Stage::Events => {
                Ok(Op::Since { cursor: self.cursor })
            }
            Stage::Tree | Stage::Fence => Ok(Op::Call {
                h,
                api: history::hash(),
                method: 0,
                input: Vec::new(),
            }),
            Stage::Projection | Stage::ProjectionFence => {
                Ok(self.projection.operation(h))
            }
            Stage::Read => Ok(self.projection.read(h, self.bytes.len())),
            _ => Err(Error::Invalid),
        }
    }

    pub(super) const fn pollable(&self) -> bool {
        !matches!(self.stage, Stage::Posted(_))
    }

    pub(super) const fn request(&self) -> Option<RequestId> {
        self.request
    }

    pub(super) const fn uncertain(&self) -> bool {
        self.uncertain
    }

    /// Read the text again where it went on, within the same bounds as any
    /// other read of a whole text.
    fn starts_over(&mut self) -> bool {
        self.tries += 1;
        self.spoilt += self.bytes.len();
        let again = self.tries < TRIES && self.spoilt <= SPOILT;
        if again {
            self.bytes.clear();
            self.stage = Stage::Baseline;
        }
        again
    }

    fn failed(&mut self, error: Error) -> bool {
        let snapshot = matches!(
            self.stage,
            Stage::Baseline
                | Stage::Tree
                | Stage::Projection
                | Stage::Read
                | Stage::Fence
                | Stage::ProjectionFence
                | Stage::Events
        );
        if snapshot && error == Error::Stale && self.starts_over() {
            return false;
        }
        let error = if snapshot && error == Error::Invalid {
            Error::Stale
        } else {
            error
        };
        self.stage = Stage::Ready(Err(error));
        snapshot
    }

    fn received(
        &mut self,
        receipt: Completion,
        source: Rd,
    ) -> Result<(), Error> {
        if matches!(self.stage, Stage::Move) {
            return self.moved(receipt);
        }
        if !matches!(self.stage, Stage::Move)
            && matches!(receipt.result, Err(Fault::Kernel(Error::Busy)))
        {
            return Ok(());
        }
        let out = receipt.result.map_err(|fault| refused(&fault))?;
        match self.stage {
            Stage::Watch => {
                unit(&out)?;
                self.stage = Stage::Move;
            }
            Stage::Baseline => self.baseline(&out)?,
            Stage::Tree => self.tree(value(&out)?)?,
            Stage::Projection => self.projected(value(&out)?)?,
            Stage::ProjectionFence => {
                self.projection.fence(value(&out)?)?;
                self.stage = Stage::Events;
            }
            Stage::Read => self.read(value(&out)?)?,
            Stage::Fence => self.fence(value(&out)?)?,
            Stage::Events => self.events(out, source)?,
            _ => return Err(Error::Invalid),
        }
        Ok(())
    }

    fn moved(&mut self, receipt: Completion) -> Result<(), Error> {
        self.uncertain |= receipt.delivery == Delivery::Uncertain;
        self.error = receipt
            .result
            .map_err(|fault| refused(&fault))
            .and_then(|out| decode::<()>(value(&out)?))
            .err();
        // The view is behind: it keeps its text and nothing moved.
        if self.error == Some(Error::Stale) {
            return Err(Error::Stale);
        }
        self.stage = Stage::Baseline;
        Ok(())
    }

    fn tree(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.tree = Some(decode(bytes)?);
        self.stage = if self.projection.header() {
            Stage::Projection
        } else {
            Stage::Read
        };
        Ok(())
    }

    fn projected(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let head = self.tree.as_ref().ok_or(Error::Invalid)?.head;
        self.stage = match self.projection.received(bytes, head)? {
            Some(bytes) => {
                self.bytes = bytes;
                Stage::Fence
            }
            None => Stage::Read,
        };
        Ok(())
    }

    const fn baseline(&mut self, out: &Out) -> Result<(), Error> {
        let Out::Events { cursor, .. } = out else {
            return Err(Error::Invalid);
        };
        self.cursor = *cursor;
        self.stage = Stage::Tree;
        Ok(())
    }

    fn read(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let named: Vec<u8>;
        let bytes = if self.projection.named() {
            named = decode(bytes)?;
            &named
        } else {
            bytes
        };
        let complete =
            self.projection.received_read(self.bytes.len(), bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        if complete {
            self.stage = Stage::Fence;
        }
        Ok(())
    }

    fn fence(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let tree: history::Tree = decode(bytes)?;
        let before = self.tree.as_ref().ok_or(Error::Invalid)?;
        if tree.head != before.head || tree.nodes != before.nodes {
            return Err(Error::Stale);
        }
        self.tree = Some(tree);
        self.stage = if self.projection.named() {
            Stage::Ready(Ok(()))
        } else if self.projection.header() {
            Stage::ProjectionFence
        } else {
            Stage::Events
        };
        Ok(())
    }

    fn events(&mut self, out: Out, source: Rd) -> Result<(), Error> {
        let Out::Events { events, .. } = out else {
            return Err(Error::Invalid);
        };
        if events.iter().any(|event| event.rd == source) {
            return Err(Error::Stale);
        }
        // The server may have dropped some. The fence has just found the
        // head that the text was read under, and a long text would lose
        // events each time it is read again.
        self.stage = Stage::Ready(Ok(()));
        Ok(())
    }

    fn install(&mut self, draft: &mut Draft) -> Result<(), Error> {
        let Stage::Posted(result) = self.stage else { return Err(Error::Busy) };
        result?;
        if draft.generation != self.generation {
            return Err(Error::Stale);
        }
        let tree = self.tree.take().ok_or(Error::Invalid)?;
        let before = draft.base()?.head;
        self.projection.install(draft, core::mem::take(&mut self.bytes))?;
        draft.tree = Some(tree);
        draft.stepped(before);
        draft.corrections = None;
        draft.flush_error = None;
        self.error
            .or_else(|| self.uncertain.then_some(Error::Cancelled))
            .map_or(Ok(()), Err)
    }
}

impl Draft {
    /// Say so where the one step from `before` to head was more than one
    /// change. Head and `before` are a state and its parent, which is
    /// always the older.
    fn stepped(&mut self, before: u64) {
        let Some(tree) = &self.tree else { return };
        let newer = before.max(tree.head);
        let step = tree.nodes.iter().find(|node| node.id == newer);
        if before != tree.head && step.is_some_and(|s| s.label == SEVERAL) {
            let said = (self.generation, String::from(PASSED));
            self.flush_notice = Some(Box::new(said));
        }
    }
}

fn unit(out: &Out) -> Result<(), Error> {
    if *out == Out::Unit { Ok(()) } else { Err(Error::Invalid) }
}

fn value(out: &Out) -> Result<&[u8], Error> {
    if let Out::Bytes(bytes) = out { Ok(bytes) } else { Err(Error::Invalid) }
}

const fn refused(fault: &Fault) -> Error {
    match fault {
        Fault::Kernel(error) => *error,
        Fault::Carrier => Error::Busy,
        Fault::Wire => Error::Invalid,
    }
}

impl Buffers {
    pub(super) fn start_history(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let Some(host) = self.host.upgrade() else {
            return Reply::err(Error::Gone);
        };
        if host.in_frame() {
            return self
                .begin_history(ctx, rd, method, input)
                .map_or_else(Reply::err, Reply::Pending);
        }
        if host.waits_bounded() {
            return decode(input)
                .and_then(|()| self.walk(ctx, rd, method))
                .unwrap_or_else(Reply::err);
        }
        self.called(ctx, rd, history::hash(), method, input).into()
    }

    fn begin_history(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
        input: &[u8],
    ) -> Result<Token, Error> {
        decode::<()>(input)?;
        self.writable(rd)?;
        self.saving_idle(ctx, rd)?;
        self.command(ctx, rd, method, Stage::Flush)
    }

    fn command(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
        from: Stage,
    ) -> Result<Token, Error> {
        let mut state = self.state.borrow_mut();
        if state.commands.len() == COMMANDS {
            return Err(Error::Busy);
        }
        let draft = drafted(&mut state, rd)?;
        if draft.stale.is_some() {
            return Err(Error::Stale);
        }
        if draft.command.is_some() {
            return Err(Error::Busy);
        }
        let generation = draft.generation;
        let projection = Projection::new(draft);
        let edits = draft.edits;
        let next = state.next_command.checked_add(1).ok_or(Error::NoSpace)?;
        state.next_command = next;
        let token = Token(next);
        drafted(&mut state, rd)?.command = Some(Box::new(Command {
            token,
            method,
            generation,
            stage: from,
            request: None,
            bytes: Vec::new(),
            projection,
            edits,
            shown: 0,
            tree: None,
            cursor: 0,
            tries: 0,
            spoilt: 0,
            uncertain: false,
            error: None,
        }));
        state.commands.insert(token, rd);
        drop(state);
        ctx.changed(rd, Kind::Attrib)?;
        Ok(token)
    }

    /// Head one revision back or on: what is pending goes down first,
    /// the move is the server's, from the head this draft shows and no
    /// other, and the draft takes the head it left. The end of the
    /// history is the server's `Invalid`, as a caller of a Buffer
    /// already reads it.
    fn walked(&self, ctx: &dyn Calls, rd: Rd, back: bool) -> Result<(), Error> {
        let before = self.moved(ctx, rd, back)?;
        self.reread(ctx, rd, self.handle(rd)?)?;
        self.on(rd, |draft| draft.stepped(before))
    }

    /// [`Self::walked`] where the server may fall silent on the move, or
    /// once it has moved. Later turns take the answer to the move and read
    /// the text: asked again, it moves twice.
    fn walk(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
    ) -> Result<Reply<Vec<u8>>, Error> {
        let (step, before) = self.step_from(ctx, rd, method == 2)?;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if !host.speaks() {
            return Err(Error::Busy);
        }
        let id = host.draft_request(step)?;
        let Some(receipt) = host.awaited(|| host.draft_completion(id)) else {
            return self.follow(ctx, rd, method, id);
        };
        let moved = receipt.result.map_err(|f| crate::host::refused(&f));
        self.on(rd, |d| d.mark_conflict(moved == Err(Error::Stale)))?;
        moved?;
        match self.reread(ctx, rd, self.handle(rd)?) {
            Err(Error::Busy) => self
                .command(ctx, rd, method, Stage::Baseline)
                .map(Reply::Pending),
            read => {
                read?;
                self.on(rd, |draft| draft.stepped(before))?;
                Ok(Reply::ok(encode(&())))
            }
        }
    }

    /// Later turns take the answer to the move that the server got as `id`.
    fn follow(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
        id: RequestId,
    ) -> Result<Reply<Vec<u8>>, Error> {
        let token = self
            .command(ctx, rd, method, Stage::Move)
            .inspect_err(|_| self.abandon(id))?;
        let mut state = self.state.borrow_mut();
        if let Some(command) = &mut drafted(&mut state, rd)?.command {
            command.request = Some(id);
        }
        Ok(Reply::Pending(token))
    }

    fn abandon(&self, id: RequestId) {
        if let Some(host) = self.host.upgrade() {
            host.abandon_draft(id);
        }
    }

    /// The move alone; the head that the draft showed before it.
    fn moved(&self, ctx: &dyn Calls, rd: Rd, back: bool) -> Result<u64, Error> {
        let (step, before) = self.step_from(ctx, rd, back)?;
        let moved = ops::ready(ctx.submit(step));
        self.on(rd, |d| d.mark_conflict(moved == Err(Error::Stale)))?;
        moved.map(|_| before)
    }

    /// The request for a move from the head that the draft shows, and
    /// that head.
    fn step_from(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        back: bool,
    ) -> Result<(Op, u64), Error> {
        if self.on(rd, |draft| draft.command.is_some())? {
            return Err(Error::Busy);
        }
        self.writable(rd)?;
        self.all_flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        let shown = self.on(rd, |d| d.revision().map(|at| (d.edits, at)))??;
        let before = self.on(rd, |draft| draft.base().map(|t| t.head))??;
        Ok((seen::step(h, shown.0, shown.1, back), before))
    }

    pub(super) fn poll_history(&self, ctx: &dyn Calls, rd: Rd) -> bool {
        let Some(mut command) =
            self.on(rd, |draft| draft.command.take()).ok().flatten()
        else {
            return false;
        };
        let before = core::mem::discriminant(&command.stage);
        let outcome = self.advance_history(ctx, rd, &mut command);
        let changed = !matches!(outcome, Ok(false));
        if let Err(error) = outcome {
            let stale = command.failed(error);
            let _ = self.on(rd, |draft| draft.mark_conflict(stale));
        }
        // A reader takes the whole text again at each event, so a piece of
        // the text that came makes none.
        let told = before != core::mem::discriminant(&command.stage);
        let _ = self.on(rd, |draft| draft.command = Some(command));
        if told {
            let _ = ctx.changed(rd, Kind::Attrib);
        }
        changed
    }

    fn advance_history(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        command: &mut Command,
    ) -> Result<bool, Error> {
        if matches!(command.stage, Stage::Unavailable) {
            return Ok(false);
        }
        if matches!(command.stage, Stage::Flush) {
            return self.history_flushed(ctx, rd, command);
        }
        if let Stage::Ready(result) = command.stage {
            let _ = ctx
                .done(command.token, result.map(|()| Out::Bytes(encode(&()))));
            command.stage = Stage::Posted(result);
            return Ok(true);
        }
        if matches!(command.stage, Stage::Posted(_)) {
            return Ok(false);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if let Some(id) = command.request {
            return self.history_received(rd, command, &host, id);
        }
        let op = command.operation(self.handle(rd)?)?;
        match host.draft_request(op) {
            Ok(id) => {
                command.request = Some(id);
                Ok(true)
            }
            Err(Error::Busy) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn history_received(
        &self,
        rd: Rd,
        command: &mut Command,
        host: &Host,
        id: RequestId,
    ) -> Result<bool, Error> {
        let Some(receipt) = host.draft_completion(id) else { return Ok(false) };
        command.request = None;
        if host.draft_unavailable() {
            command.uncertain = true;
            command.stage = Stage::Unavailable;
            return Ok(true);
        }
        command.received(receipt, self.on(rd, |draft| draft.over)?)?;
        Ok(true)
    }

    fn history_flushed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        command: &mut Command,
    ) -> Result<bool, Error> {
        if let Some(error) = self.on(rd, |draft| draft.flush_error)? {
            return Err(error);
        }
        match self.freeze_owned(ctx, rd) {
            Ok(()) | Err(Error::NoSpace) => {}
            Err(error) => return Err(error),
        }
        if !self.history_acknowledged(ctx, rd)? {
            return Ok(false);
        }
        command.shown = self.on(rd, |draft| draft.revision())??;
        command.stage = Stage::Watch;
        Ok(true)
    }

    pub(crate) fn take_history(
        &self,
        ctx: &dyn Calls,
        token: Token,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let rd = *state.commands.get(&token).ok_or(Error::Invalid)?;
        let draft = drafted(&mut state, rd)?;
        let mut command = draft.command.take().ok_or(Error::Invalid)?;
        let result = command.install(draft);
        if let Err(error) = result {
            draft.mark_conflict(error == Error::Stale);
        }
        state.commands.remove(&token);
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        result
    }

    pub(super) fn orphaned_history(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let token = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Draft(draft)) => draft
                .command
                .as_ref()
                .filter(|command| !command.pollable())
                .map(|command| command.token),
            _ => None,
        };
        let Some(token) = token else { return Ok(()) };
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if !host.history_needed(token) {
            self.take_history(ctx, token)?;
        }
        Ok(())
    }

    #[cfg(feature = "test-counters")]
    pub(crate) fn tree_copies(&self, rd: Rd) -> Option<u64> {
        self.on(rd, |draft| draft.tree_copies.get()).ok()
    }
}

#[cfg(test)]
#[path = "history_turn_tests.rs"]
pub(super) mod tests;
