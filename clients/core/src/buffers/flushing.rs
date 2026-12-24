//! Frozen revision boundaries; later local edits remain in the next batch.

use core::ops::Bound::{Excluded, Unbounded};

use reovim_client_api::draft;
use reovim_kernel_interface::{Error, Kind, Op, Out};
use reovim_sdk::{decode, encode};
use reovim_text_api::{bytes, history, pages, readback, text};

use super::{
    Box, Buffers, Calls, Draft, Hash, Node, Rc, Rd, State, String, Vec,
    canonical, predicted, seen,
};
use crate::{Completion, Delivery, Host, RequestId};

#[cfg(test)]
#[path = "flushing/bound_tests.rs"]
mod bound_tests;
mod carry;
mod compose;
mod credit;
pub(super) use credit::Credit;
#[cfg(test)]
#[path = "flushing/publication_tests.rs"]
mod publication_tests;
mod reconcile;
mod waiting;
pub(super) use compose::Working;
use compose::{Composer, Image, Write};

// Bound deferred revision boundaries and their retained snapshot/edit data.
const FROZEN_BATCHES: usize = 256;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Freeze {
    Idle,
    Waiting,
    Paused,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Part {
    Send,
    Corrections,
    History,
    ReconcileHistory,
    ReconcileCorrections,
    ReconcileRead,
    ReconcileFence,
    PageShape,
    PageFence,
}

enum Stage {
    Composing,
    /// It waits without a text of its own.
    Late,
    Submit,
    Waiting(RequestId),
    Refresh(RequestId),
    Ready,
    Failed(Error),
    Uncertain,
}

pub(super) struct Flush {
    api: Hash,
    edits: Vec<text::Edit>,
    raw: Option<bytes::Edit>,
    composer: Option<Composer>,
    steps: super::VecDeque<Write>,
    image: Option<Image>,
    /// The revision the first write makes; each later one is one on.
    first: u64,
    completed: usize,
    expected: u64,
    /// The text with these edits in it; [`Flush::follows`] makes it
    /// late where many batches wait on a large text.
    bytes: Rc<Vec<u8>>,
    geometry: canonical::Geometry,
    page_shape: Option<pages::Shape>,
    generation: u64,
    /// The generation the draft has while no edit is made after these.
    shown: u64,
    pub(super) predicted: history::Tree,
    part: Part,
    stage: Stage,
    receipt: Option<Completion>,
    corrections: Option<readback::Changed>,
    tree: Option<history::Tree>,
    cancelled: bool,
    resolved: bool,
    server: usize,
    transport_unknown: bool,
    credit: usize,
}

impl Flush {
    pub(in crate::buffers) const fn published(&mut self, revision: u64) {
        self.predicted.published = revision;
        if let Some(tree) = self.tree.as_mut() {
            tree.published = revision;
        }
        if let Stage::Waiting(id) = self.stage
            && matches!(
                self.part,
                Part::History
                    | Part::ReconcileHistory
                    | Part::ReconcileFence
                    | Part::PageFence
            )
        {
            self.stage = Stage::Refresh(id);
        }
    }

    fn new(draft: &mut Draft) -> Result<Self, Error> {
        let expected = draft.base()?.head;
        let predicted = draft.tree()?;
        let credit = charge(draft)?;
        let composer = draft
            .working
            .take()
            .filter(|log| log.overflow)
            .map(|log| log.compose(draft.bytes.clone(), draft.raw));
        let composing = composer.is_some();
        let image = composer.as_ref().map(Composer::image);
        Ok(Self {
            api: draft.edits,
            edits: core::mem::take(&mut draft.pending),
            raw: None,
            composer,
            steps: super::VecDeque::new(),
            image,
            first: predicted.head,
            completed: 0,
            expected,
            bytes: draft.bytes.clone(),
            geometry: canonical::Geometry::of(draft),
            page_shape: None,
            generation: draft.generation,
            shown: draft.generation,
            predicted,
            part: Part::Send,
            stage: if composing { Stage::Composing } else { Stage::Submit },
            receipt: None,
            corrections: None,
            tree: None,
            cancelled: false,
            resolved: false,
            server: 0,
            transport_unknown: false,
            credit,
        })
    }

    pub(super) const fn late(&self) -> bool {
        matches!(self.stage, Stage::Late)
    }

    /// The text of a batch frozen without one, from the batch before.
    fn follows(&mut self, before: &[u8]) -> Result<(), Error> {
        let mut next = before.to_vec();
        for edit in &self.edits {
            next =
                super::spliced(&next, edit.at, edit.len, edit.text.as_bytes())?;
        }
        self.bytes = Rc::new(next);
        self.stage = Stage::Submit;
        Ok(())
    }

    const fn pending(&self) -> bool {
        !matches!(self.stage, Stage::Failed(_))
    }

    fn uncertain(&self) -> bool {
        if self.resolved {
            return false;
        }
        if self.transport_unknown {
            return true;
        }
        if self.cancelled && self.pending() && self.receipt.is_none() {
            return true;
        }
        self.receipt
            .as_ref()
            .is_some_and(|receipt| receipt.delivery == Delivery::Uncertain)
    }

    fn operation(&self, h: super::Handle) -> Op {
        if self.part == Part::ReconcileRead {
            return Op::Read {
                h,
                at: self.geometry.origin + self.server as u64,
                len: self.read_length(),
            };
        }
        if self.part == Part::Send
            && let Some(edit) = &self.raw
        {
            return Op::Call {
                h,
                api: bytes::hash(),
                method: 2,
                input: encode(&bytes::Replace {
                    expected: self.expected,
                    edits: alloc::vec![self.global_raw(edit)],
                }),
            };
        }
        if self.part == Part::Send {
            let many = text::Many {
                expected: self.expected,
                edits: self.global_edits(),
            };
            return seen::many(h, self.api, &many);
        }
        let (api, method, input) = match self.part {
            Part::Corrections | Part::ReconcileCorrections => {
                (readback::hash(), 0, encode(&self.expected))
            }
            Part::History
            | Part::ReconcileHistory
            | Part::ReconcileFence
            | Part::PageFence => (history::hash(), 0, Vec::new()),
            Part::PageShape => (pages::hash(), 0, Vec::new()),
            Part::Send | Part::ReconcileRead => unreachable!(),
        };
        Op::Call { h, api, method, input }
    }

    fn submit(&mut self, host: &Host, h: super::Handle) -> Result<bool, Error> {
        match host.draft_request(self.operation(h)) {
            Ok(id) => {
                self.stage = Stage::Waiting(id);
                Ok(true)
            }
            Err(Error::Busy) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn received(
        &mut self,
        receipt: Completion,
        readback: bool,
    ) -> Result<(), Error> {
        if self.part == Part::Send {
            self.transport_unknown = false;
            return self.sent(receipt, readback);
        }
        if matches!(self.stage, Stage::Refresh(_)) {
            self.stage = Stage::Submit;
            return Ok(());
        }
        let bytes = result(&receipt)?;
        match self.part {
            Part::Corrections => {
                self.corrections = Some(decode(bytes)?);
                self.part = Part::History;
                self.stage = Stage::Submit;
            }
            Part::History => {
                self.tree = Some(decode(bytes)?);
                self.page_after_history();
            }
            Part::PageShape => self.shape_received(bytes)?,
            Part::PageFence => self.page_fenced(bytes)?,
            Part::Send => unreachable!(),
            Part::ReconcileHistory => {
                return self.reconcile_head(bytes, readback);
            }
            Part::ReconcileCorrections => {
                return self.reconcile_corrections(bytes);
            }
            Part::ReconcileRead => return self.reconcile_bytes(bytes),
            Part::ReconcileFence => return self.reconcile_fence(bytes),
        }
        Ok(())
    }

    fn sent(
        &mut self,
        mut receipt: Completion,
        readback: bool,
    ) -> Result<(), Error> {
        receipt.cancelled |= self.cancelled;
        if receipt.cancelled && receipt.delivery != Delivery::Withdrawn {
            receipt.delivery = Delivery::Uncertain;
        }
        let uncertain = receipt.delivery == Delivery::Uncertain;
        let outcome = result(&receipt)
            // An older Server answers nothing to edits of a text.
            .and_then(|made| match made {
                [] => Ok(self.step_head()),
                _ => decode(made),
            })
            .and_then(|made| self.numbered(made));
        self.receipt = Some(receipt);
        if uncertain && outcome.is_err() {
            self.stage = Stage::Uncertain;
            return outcome;
        }
        outcome?;
        self.accept_image()?;
        if self.next_step() {
            return Ok(());
        }
        self.part = if readback { Part::Corrections } else { Part::History };
        self.stage = Stage::Submit;
        Ok(())
    }

    fn read_length(&self) -> u32 {
        let len = if self.geometry.stride.is_some() {
            self.bytes.len().saturating_sub(self.server).min(64 * 1024)
        } else {
            64 * 1024
        };
        u32::try_from(len).expect("bounded read")
    }

    fn global_edits(&self) -> Vec<text::Edit> {
        let mut edits = self.edits.clone();
        if self.image.is_none() {
            return edits;
        }
        for edit in &mut edits {
            edit.at += self.geometry.origin;
        }
        edits
    }

    fn global_raw(&self, edit: &bytes::Edit) -> bytes::Edit {
        let mut edit = edit.clone();
        edit.at += self.geometry.origin;
        edit
    }

    const fn page_after_history(&mut self) {
        if self.geometry.stride.is_some() {
            self.part = Part::PageShape;
            self.stage = Stage::Submit;
        } else {
            self.stage = Stage::Ready;
        }
    }

    fn shape_received(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let shape: pages::Shape = decode(bytes)?;
        if shape.generation == 0
            || Some(shape.stride) != self.geometry.stride
            || shape.rows.checked_mul(u64::from(shape.stride))
                != Some(shape.length)
            || shape.length != self.geometry.length
        {
            return Err(Error::Stale);
        }
        self.page_shape = Some(shape);
        self.part = Part::PageFence;
        self.stage = Stage::Submit;
        Ok(())
    }

    fn page_fenced(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let tree: history::Tree = decode(bytes)?;
        let before = self.tree.as_ref().ok_or(Error::Invalid)?;
        if tree.head != before.head || tree.nodes != before.nodes {
            return Err(Error::Stale);
        }
        self.tree = Some(tree);
        self.stage = Stage::Ready;
        Ok(())
    }

    /// The write now loaded made the revision `made`.
    fn numbered(&mut self, made: u64) -> Result<(), Error> {
        let guess = self.step_head();
        self.first += predicted::number(&mut self.predicted, guess, made)?;
        Ok(())
    }

    /// As much later as the flush before this one was numbered.
    fn renumbered(&mut self, from: u64, by: u64) {
        predicted::renumber(&mut self.predicted, from, by);
        self.expected += by;
        self.first += by;
    }

    fn install(&self, draft: &mut Draft) -> Result<(), Error> {
        let tree = self.tree.clone().ok_or(Error::Invalid)?;
        if tree.head != self.predicted.head {
            return Err(Error::Stale);
        }
        let Some(change) = self.corrections.clone() else {
            return install_metadata(draft, tree, self.page_shape.clone());
        };
        if change.revision != tree.head {
            return Err(Error::Stale);
        }
        if canonical::unchanged(&self.bytes, self.geometry, &change)?
            && (draft.working.is_some()
                || !draft.pending.is_empty()
                || !draft.queued.is_empty())
        {
            return install_metadata(draft, tree, self.page_shape.clone());
        }
        if draft.working.is_some()
            || !draft.pending.is_empty()
            || !draft.queued.is_empty()
        {
            return Err(Error::Stale);
        }
        if self.geometry.stride.is_some()
            && canonical::Geometry::of(draft) != self.geometry
        {
            return Err(Error::Stale);
        }
        canonical::corrected_shape(
            draft,
            self.shown,
            tree,
            change,
            self.page_shape.clone(),
        )?;
        Ok(())
    }

    fn notice(&self, draft: &mut Draft) {
        if self.raw.is_some() && self.completed != 0 {
            let steps = self.completed + 1;
            draft.flush_notice = Some(Box::new((
                self.generation,
                alloc::format!("large raw change saved in {steps} steps"),
            )));
        }
    }

    fn metadata_ready(&self) -> Result<bool, Error> {
        if !matches!(self.stage, Stage::Ready) {
            return Ok(false);
        }
        let tree = self.tree.as_ref().ok_or(Error::Invalid)?;
        if tree.head != self.predicted.head {
            return Err(Error::Stale);
        }
        let Some(change) = self.corrections.as_ref() else { return Ok(true) };
        if change.revision != tree.head {
            return Err(Error::Stale);
        }
        canonical::unchanged(&self.bytes, self.geometry, change)
    }
}

fn install_metadata(
    draft: &mut Draft,
    tree: history::Tree,
    shape: Option<pages::Shape>,
) -> Result<(), Error> {
    super::paging::same_shape(draft, shape.as_ref())?;
    draft.tree = Some(tree);
    if let (Some(page), Some(shape)) = (&mut draft.paging, shape) {
        page.shape = shape;
    }
    Ok(())
}

fn history_ack(state: &mut State, rd: Rd) -> Result<bool, Error> {
    let State { nodes, frozen_credit, .. } = state;
    let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
        return Err(Error::Gone);
    };
    let Some(flush) = draft.flush.as_ref() else {
        return Ok(draft.pending.is_empty() && draft.working.is_none());
    };
    if !matches!(flush.stage, Stage::Ready) {
        return Ok(false);
    }
    // Undo reads the whole text again, with what was written anew.
    flush.metadata_ready()?;
    let tree = flush.tree.clone().ok_or(Error::Invalid)?;
    let shape = flush.page_shape.clone();
    install_metadata(draft, tree, shape)?;
    let flush = draft.flush.take().ok_or(Error::Invalid)?;
    flush.notice(draft);
    advance(draft, &flush, frozen_credit)?;
    draft.flush_error = None;
    Ok(draft.flush.is_none()
        && draft.queued.is_empty()
        && draft.pending.is_empty()
        && draft.working.is_none())
}

fn draft_capture_head(
    draft: &Draft,
    generation: u64,
) -> Result<Option<u64>, Error> {
    if let Some(error) = draft.flush_error {
        return Err(error);
    }
    draft.flush.as_ref().map_or_else(
        || Ok(Some(draft.tree.as_ref().ok_or(Error::Denied)?.head)),
        |flush| capture_head(draft, flush, generation),
    )
}

fn capture_head(
    draft: &Draft,
    flush: &Flush,
    generation: u64,
) -> Result<Option<u64>, Error> {
    if flush.generation > generation {
        return Ok(Some(draft.tree.as_ref().ok_or(Error::Denied)?.head));
    }
    if !matches!(flush.stage, Stage::Ready) {
        return Ok(None);
    }
    flush.metadata_ready()?;
    if flush.generation == generation {
        return Ok(Some(flush.tree.as_ref().ok_or(Error::Invalid)?.head));
    }
    // The next sync puts what was written anew under the later edits.
    Ok(None)
}

fn result(receipt: &Completion) -> Result<&[u8], Error> {
    match &receipt.result {
        Ok(Out::Bytes(bytes)) => Ok(bytes),
        Err(crate::Fault::Kernel(error)) => Err(*error),
        Err(crate::Fault::Carrier) => Err(Error::Busy),
        Ok(_) | Err(crate::Fault::Wire) => Err(Error::Invalid),
    }
}

impl Draft {
    pub(super) fn flush_status(&self) -> draft::Status {
        let pending = self.command.is_some()
            || self.freeze == Freeze::Waiting
            || !self.queued.is_empty()
            || self.flush.as_ref().is_some_and(|f| f.pending());
        let uncertain = self.flush.as_ref().is_some_and(|f| f.uncertain())
            || self.command.as_ref().is_some_and(|c| c.uncertain());
        let error =
            self.flush_error.or_else(|| self.stale.map(|_| Error::Stale));
        let error =
            error.or_else(|| self.holds_refused().then_some(Error::NoSpace));
        let error =
            error.map_or_else(String::new, |e| crate::fault::word(e).into());
        let (notice, message) =
            self.flush_notice.as_deref().cloned().unwrap_or_default();
        draft::Status {
            pending,
            uncertain,
            error,
            notice,
            message,
            // Where the server writes a part of the text anew, an edit that
            // moves text stands on what it answers.
            held: self.command.is_some()
                || (self.readback && pending && !self.carries()),
        }
    }
}

impl Buffers {
    pub(super) fn clear_flush(&self, rd: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let State { nodes, frozen_credit, .. } = &mut *state;
        let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
            return Err(Error::Gone);
        };
        frozen_credit.release_draft(draft);
        let requests = abandoned(draft);
        draft.flush = None;
        draft.queued.clear();
        draft.flush_error = None;
        // Changes taken back are not in the text that goes.
        let _ = draft.refused.take_if(|r| r.holds());
        draft.freeze = Freeze::Idle;
        drop(state);
        self.abandon_requests(requests);
        Ok(())
    }

    pub(super) fn abandon_requests(&self, requests: Vec<RequestId>) {
        let Some(host) = self.host.upgrade() else { return };
        for request in requests {
            host.abandon_draft(request);
        }
    }

    pub(super) fn flush_owned(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let changed = prepare(&mut self.state.borrow_mut(), rd)?;
        if changed {
            ctx.changed(rd, Kind::Attrib)?;
        }
        Ok(())
    }

    pub(super) fn freeze_owned(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let State { nodes, frozen_credit, .. } = &mut *state;
        let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
            return Err(Error::Invalid);
        };
        let changed = freeze_draft(draft, frozen_credit)?;
        drop(state);
        if changed {
            ctx.changed(rd, Kind::Attrib)?;
        }
        Ok(())
    }

    pub(super) fn history_acknowledged(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bool, Error> {
        let mut state = self.state.borrow_mut();
        let done = history_ack(&mut state, rd)?;
        drop(state);
        if done {
            ctx.changed(rd, Kind::Attrib)?;
        }
        Ok(done)
    }

    pub(in crate::buffers) fn save_head(
        &self,
        rd: Rd,
        generation: u64,
    ) -> Result<Option<u64>, Error> {
        self.on(rd, |draft| draft_capture_head(draft, generation))?
    }

    pub(crate) fn poll(&self, ctx: &dyn Calls) {
        self.poll_owned_save(ctx);
        let Some(rd) = self.next_flush() else { return };
        if self.poll_history(ctx, rd) {
            return;
        }
        if self.compose_flush(ctx, rd) {
            return;
        }
        let Some(mut flush) =
            self.on(rd, |draft| draft.flush.take()).ok().flatten()
        else {
            return;
        };
        let outcome = self.advance_flush(rd, &mut flush);
        let refused = outcome == Err(Error::Stale)
            && flush.part == Part::Send
            && !flush.uncertain();
        let changed = !matches!(outcome, Ok(false));
        let _ = finish_turn(&mut self.state.borrow_mut(), rd, flush, outcome);
        if refused && let Err(error) = self.retire_eol(ctx, rd) {
            // poll has no caller to return to. Keep the failure on the
            // draft for its next status read while it still exists.
            let _ = self.on(rd, |draft| draft.flush_error = Some(error));
        }
        if changed {
            let _ = ctx.changed(rd, Kind::Attrib);
        }
    }

    fn compose_flush(&self, ctx: &dyn Calls, rd: Rd) -> bool {
        let changed = self.on(rd, compose_draft).unwrap_or(false);
        if changed {
            let _ = ctx.changed(rd, Kind::Attrib);
        }
        changed
    }

    fn next_flush(&self) -> Option<Rd> {
        let mut state = self.state.borrow_mut();
        let after = state.flush_cursor.map_or(Unbounded, Excluded);
        let next = state
            .nodes
            .range((after, Unbounded))
            .find_map(pollable)
            .or_else(|| state.nodes.iter().find_map(pollable))?;
        state.flush_cursor = Some(next);
        Some(next)
    }

    fn advance_flush(&self, rd: Rd, flush: &mut Flush) -> Result<bool, Error> {
        if self.save_holds(rd, flush.generation) {
            return Ok(false);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if matches!(flush.stage, Stage::Uncertain) {
            flush.part = Part::ReconcileHistory;
            flush.stage = Stage::Submit;
            return Ok(true);
        }
        if matches!(flush.stage, Stage::Submit) {
            return flush.submit(&host, self.handle(rd)?);
        }
        let (Stage::Waiting(id) | Stage::Refresh(id)) = flush.stage else {
            return Ok(false);
        };
        let uncertain = flush.part == Part::Send && host.draft_uncertain(id);
        let changed = uncertain != flush.transport_unknown;
        flush.transport_unknown = uncertain;
        let Some(receipt) = host.draft_completion(id) else {
            return Ok(changed);
        };
        let (guess, first) = (flush.step_head(), flush.first);
        let outcome =
            flush.received(receipt, self.on(rd, |draft| draft.readback)?);
        let by = flush.first - first;
        self.on(rd, |draft| {
            let later = draft.queued.iter_mut();
            later.for_each(|next| next.renumbered(guess, by));
        })?;
        outcome.map(|()| true)
    }

    pub(super) fn cancel_flush(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let id = self.on(rd, cancel)??;
        if let Some(id) = id {
            cancel_request(&host, id)?;
        }
        ctx.changed(rd, Kind::Attrib)
    }
}

pub(super) fn abandoned(draft: &Draft) -> Vec<RequestId> {
    let command = draft.command.as_ref().and_then(|command| command.request());
    draft
        .flush
        .iter()
        .chain(draft.queued.iter())
        .filter_map(|flush| match flush.stage {
            Stage::Waiting(id) | Stage::Refresh(id) => Some(id),
            _ => None,
        })
        .chain(command)
        .collect()
}

fn compose_draft(draft: &mut Draft) -> bool {
    let tail = draft.queued.back_mut().or(draft.flush.as_mut());
    let Some(flush) = tail.filter(|f| matches!(f.stage, Stage::Composing))
    else {
        return false;
    };
    if let Err(error) = flush.compose_turn() {
        flush.stage = Stage::Failed(error);
        draft.flush_error = Some(error);
    }
    true
}

fn finish_turn(
    state: &mut State,
    rd: Rd,
    flush: Box<Flush>,
    outcome: Result<bool, Error>,
) -> Result<(), Error> {
    let State { nodes, frozen_credit, .. } = state;
    let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
        return Err(Error::Invalid);
    };
    let ready = outcome.and_then(|_| {
        if !flush.metadata_ready()? {
            return Ok(false);
        }
        let tree = flush.tree.clone().ok_or(Error::Invalid)?;
        install_metadata(draft, tree, flush.page_shape.clone())?;
        Ok(true)
    });
    if ready == Ok(true) {
        // Canonical byte changes wait for sync's generation observation.
        flush.notice(draft);
        advance(draft, &flush, frozen_credit)?;
        draft.flush_error = None;
        if draft.freeze == Freeze::Waiting {
            let _ = prepare_draft(draft, frozen_credit);
        }
        return Ok(());
    }
    record(draft, flush, ready.map(|_| ()));
    Ok(())
}

fn pollable((rd, node): (&Rd, &Node)) -> Option<Rd> {
    let Node::Draft(draft) = node else { return None };
    if draft.command.as_ref().is_some_and(|command| command.pollable()) {
        return Some(*rd);
    }
    if draft.queued.back().is_some_and(|f| matches!(f.stage, Stage::Composing))
    {
        return Some(*rd);
    }
    let flush = draft.flush.as_ref()?;
    matches!(
        flush.stage,
        Stage::Composing
            | Stage::Submit
            | Stage::Waiting(_)
            | Stage::Refresh(_)
            | Stage::Uncertain
    )
    .then_some(*rd)
}

fn prepare(state: &mut State, rd: Rd) -> Result<bool, Error> {
    let State { nodes, frozen_credit, .. } = state;
    let Some(Node::Draft(draft)) = nodes.get_mut(&rd) else {
        return Err(Error::Invalid);
    };
    prepare_draft(draft, frozen_credit)
}

fn prepare_draft(
    draft: &mut Draft,
    credit: &mut Credit,
) -> Result<bool, Error> {
    if draft.freeze == Freeze::Paused {
        return Ok(false);
    }
    if let Some(mut flush) = draft.flush.take() {
        let outcome = ready(draft, &mut flush, credit);
        if outcome.is_err() || !matches!(flush.stage, Stage::Ready) {
            record(draft, flush, outcome);
        } else {
            flush.notice(draft);
            advance(draft, &flush, credit)?;
        }
    }
    freeze_draft(draft, credit)
}

/// The next batch takes the place of `done`.
fn advance(
    draft: &mut Draft,
    done: &Flush,
    credit: &mut Credit,
) -> Result<(), Error> {
    draft.flush = draft.queued.pop_front();
    credit.release(done);
    let Some(next) = draft.flush.as_mut().filter(|next| next.late()) else {
        return Ok(());
    };
    next.follows(&done.bytes)?;
    credit.follows(next);
    Ok(())
}

fn freeze_draft(draft: &mut Draft, credit: &mut Credit) -> Result<bool, Error> {
    if draft.freeze == Freeze::Paused {
        return Err(Error::Cancelled);
    }
    if draft.stale.is_some() {
        return Err(Error::Stale);
    }
    if (draft.pending.is_empty() && draft.working.is_none())
        || draft.tree.is_none()
    {
        return Ok(false);
    }
    if draft
        .queued
        .back()
        .or(draft.flush.as_ref())
        .is_some_and(|f| f.composer.is_some())
        || draft.queued.len() + usize::from(draft.flush.is_some())
            == FROZEN_BATCHES
    {
        draft.freeze = Freeze::Waiting;
        return Err(Error::NoSpace);
    }
    let Some(late) = credit.admits(draft)? else {
        draft.freeze = Freeze::Waiting;
        return Err(Error::NoSpace);
    };
    let mut flush = Box::new(Flush::new(draft)?);
    if late {
        flush.bytes = Rc::default();
        flush.stage = Stage::Late;
    }
    credit.retain(&flush);
    if draft.flush.is_none() {
        draft.flush = Some(flush);
    } else {
        draft.queued.push_back(flush);
    }
    draft.freeze = Freeze::Idle;
    draft.flush_error = None;
    Ok(true)
}

fn charge(draft: &Draft) -> Result<usize, Error> {
    let mut bytes = core::mem::size_of::<Flush>() + 65_536;
    if let Some(working) = &draft.working {
        bytes = bytes.checked_add(working.credit()?).ok_or(Error::NoSpace)?;
    }
    for edit in &draft.pending {
        let held = core::mem::size_of::<text::Edit>() + edit.text.len();
        bytes = bytes.checked_add(held).ok_or(Error::NoSpace)?;
    }
    for node in &draft.base()?.nodes {
        let held =
            2 * (core::mem::size_of::<history::Node>() + node.label.len());
        bytes = bytes.checked_add(held).ok_or(Error::NoSpace)?;
    }
    Ok(bytes)
}

fn ready(
    draft: &mut Draft,
    flush: &mut Flush,
    credit: &mut Credit,
) -> Result<(), Error> {
    match flush.stage {
        Stage::Ready if flush.carried(draft, credit)? => Ok(()),
        Stage::Ready => flush.install(draft),
        Stage::Failed(error) if error != Error::Stale => {
            flush.stage = if flush.composer.is_some() {
                Stage::Composing
            } else {
                Stage::Submit
            };
            if flush.part == Part::Send {
                flush.receipt = None;
                flush.cancelled = false;
                flush.resolved = false;
            }
            draft.flush_error = None;
            Ok(())
        }
        _ => Ok(()),
    }
}

fn record(
    draft: &mut Draft,
    mut flush: Box<Flush>,
    outcome: Result<(), Error>,
) {
    if matches!(flush.stage, Stage::Ready) && flush.resolved {
        draft.freeze = Freeze::Idle;
        draft.flush_error = None;
    }
    if let Err(error) = outcome {
        draft.mark_conflict(error == Error::Stale);
        draft.flush_error = Some(error);
        if error == Error::Cancelled {
            draft.freeze = Freeze::Paused;
        }
        flush.stage = if flush.part == Part::Send && flush.uncertain() {
            Stage::Uncertain
        } else {
            Stage::Failed(error)
        };
    }
    draft.flush = Some(flush);
}

fn cancel_request(host: &Host, id: RequestId) -> Result<(), Error> {
    match host.cancel_draft(id) {
        Ok(()) | Err(Error::Invalid) => Ok(()),
        Err(error) => Err(error),
    }
}

fn cancel(draft: &mut Draft) -> Result<Option<RequestId>, Error> {
    let flush =
        draft.flush.as_mut().filter(|f| f.pending()).ok_or(Error::Invalid)?;
    flush.cancelled = true;
    if flush.part != Part::Send {
        return Ok(None);
    }
    match flush.stage {
        Stage::Waiting(id) => Ok(Some(id)),
        Stage::Composing | Stage::Submit => {
            flush.stage = Stage::Failed(Error::Cancelled);
            draft.flush_error = Some(Error::Cancelled);
            draft.freeze = Freeze::Paused;
            Ok(None)
        }
        _ => Ok(None),
    }
}
