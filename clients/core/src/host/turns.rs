//! Frame event caches and replies retain their cursors under backpressure.

use super::{
    Answer, Error, Event, Fault, Handle, Host, Kind, ModuleId, Op, Out, ROOT,
    Rd, Reply, RequestId, Token, Vec, VecDeque,
};

use super::waits::PATIENCE;

/// How many changes without an answer are kept. Each holds a request.
const CHANGES: usize = 4;

#[derive(Default)]
pub(super) struct Turns {
    /// The events asked for, and when.
    event: Option<(RequestId, u64)>,
    /// How long the last such answer took.
    pub(super) took: u64,
    /// Whether something was refused while the server said nothing.
    pub(super) missed: bool,
    replies: Vec<RequestId>,
    /// Changes without an answer yet, for whoever asks them again. Of the
    /// writes of a handle only the last.
    changes: Vec<(RequestId, Op)>,
    reply: Option<Op>,
    fault: Option<Fault>,
    sweep: Option<(u64, Rd)>,
    serving: VecDeque<(Token, Token)>,
    discovery: Option<(RequestId, FixedPart)>,
    discovering: Option<(Token, Op)>,
    discovery_error: Option<Error>,
}

#[derive(Clone, Copy)]
enum FixedPart {
    System,
    Declarations,
}

enum From {
    Unsaid,
    Event(u64),
    Sweep(Rd),
}

struct Announcement {
    rd: Rd,
    kind: Kind,
    from: From,
}

impl Turns {
    /// Whether an op a remote asked for is still to be answered.
    pub(super) fn serves(&self) -> bool {
        self.reply.is_some()
            || self.discovering.is_some()
            || !self.serving.is_empty()
    }

    /// Nobody waits for the answer to `id` now. Only that of a `change`
    /// is kept.
    pub(super) fn dropped(&mut self, id: RequestId, change: Option<Op>) {
        self.missed = true;
        match change {
            Some(change) => self.changes.push((id, change)),
            None => self.replies.push(id),
        }
        if self.changes.len() > CHANGES {
            let (id, _) = self.changes.remove(0);
            self.replies.push(id);
        }
    }

    /// The request of `change`, where that was asked before. A write
    /// behind another one of its handle is a new one.
    pub(super) fn owed(&mut self, change: &Op) -> Option<RequestId> {
        let at = self.changes.iter().position(|(_, had)| had == change);
        let known = at.map(|at| self.changes.remove(at).0);
        if let Op::Write { h, .. } = change {
            self.forgotten(
                |op| matches!(op, Op::Write { h: of, .. } if of == h),
            );
        }
        known
    }

    /// `h` closes, and nobody asks for its changes again.
    pub(super) fn disowned(&mut self, h: Handle) {
        self.forgotten(|op| {
            matches!(op, Op::Write { h: of, .. } | Op::Call { h: of, .. }
                if *of == h)
        });
    }

    fn forgotten(&mut self, gone: impl Fn(&Op) -> bool) {
        let gone = self.changes.extract_if(.., |(_, op)| gone(op));
        self.replies.extend(gone.map(|(id, _)| id));
    }
}

impl Host {
    /// Local draft `history.tree` calls, invisible to a wire observer.
    /// Returns `None` before the draft service is bound.
    ///
    /// ```
    /// let rig = reovim_rig::Rig::new("unbound-drafts");
    /// assert_eq!(rig.host().draft_tree_reads(), None);
    /// ```
    #[cfg(feature = "test-counters")]
    #[must_use]
    pub fn draft_tree_reads(&self) -> Option<u64> {
        let buffers = self.drafts.borrow().as_ref()?.buffers.upgrade()?;
        Some(buffers.tree_reads.get())
    }

    pub(super) fn request_events(&self) {
        if self.turns.borrow().event.is_some() {
            return;
        }
        match self.wire.borrow_mut().owned_events() {
            Ok(id) => self.turns.borrow_mut().event = Some((id, self.now())),
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => self.turns.borrow_mut().fault = Some(fault),
        }
    }

    /// The events since the last ask, unless the server is silent.
    pub(super) fn drain_bounded(&self) {
        self.drain_events();
        self.request_events();
        self.drain_events();
    }

    /// Other requests on their way are not waited for: an ask for events
    /// goes behind them.
    fn drain_events(&self) {
        let on_time = || {
            let asked = self.turns.borrow().event.map(|(_, at)| at);
            asked.is_some_and(|at| self.now().saturating_sub(at) < PATIENCE)
        };
        while on_time() && self.wire.borrow().events_only() {
            self.wait_turn();
        }
    }

    pub(crate) fn wait_turn(&self) {
        let mut wire = self.wire.borrow_mut();
        wire.poll_owned();
        if wire.busy() {
            wire.wait_turn();
        }
        drop(wire);
        self.poll_events();
        // Answers left lying here would take the room of later requests.
        self.poll_reply();
    }

    pub(super) fn poll_metadata(&self) -> Option<Fault> {
        self.poll_events();
        self.poll_reply();
        self.poll_discovery();
        self.poll_facts();
        self.poll_posts();
        self.turns.borrow().fault.clone()
    }

    /// What was refused meanwhile is read and drawn again.
    fn tell_missed(&self) {
        if core::mem::take(&mut self.turns.borrow_mut().missed) {
            self.state.borrow_mut().push(Event {
                seq: 0,
                rd: ROOT,
                kind: Kind::Overflow,
                child: None,
            });
        }
    }

    fn poll_events(&self) {
        let Some((id, at)) = self.turns.borrow().event else { return };
        let before = self.wire.borrow().event_cursor();
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        let took = self.now().saturating_sub(at);
        self.turns.borrow_mut().event = None;
        self.turns.borrow_mut().took = took;
        match receipt.result {
            Ok(Out::Events { events, .. }) => {
                self.cache_events(&events, before);
                self.tell_missed();
            }
            Err(fault) => self.turns.borrow_mut().fault = Some(fault),
            Ok(_) => self.turns.borrow_mut().fault = Some(Fault::Wire),
        }
    }

    pub(super) fn cache_events(&self, events: &[Event], after: u64) {
        self.turns.borrow_mut().fault = None;
        let mut state = self.state.borrow_mut();
        for event in events.iter().filter(|event| event.seq > after) {
            state.push(*event);
            self.changed();
        }
    }

    /// Take every answer that nobody waits for.
    fn poll_reply(&self) {
        let asked = core::mem::take(&mut self.turns.borrow_mut().replies);
        for id in asked {
            let receipt = self.wire.borrow_mut().take_completion(id);
            match receipt {
                Some(receipt) => self.collected(receipt.result),
                None => self.turns.borrow_mut().replies.push(id),
            }
        }
    }

    fn collected(&self, result: Result<Out, Fault>) {
        match result {
            Err(fault @ (Fault::Carrier | Fault::Wire)) => {
                self.turns.borrow_mut().fault = Some(fault);
            }
            Ok(Out::Handle(h)) => {
                let _ = self.background(&Op::Close { h });
            }
            _ => {}
        }
    }

    pub(super) fn background(&self, op: &Op) -> Result<(), Fault> {
        let id = self.wire.borrow_mut().submit_owned(op.clone())?;
        self.turns.borrow_mut().replies.push(id);
        Ok(())
    }

    pub(super) fn serve_owned(&self) -> usize {
        let count = self.serve_one();
        self.announce_owned();
        count
    }

    fn serve_one(&self) -> usize {
        let pending = self.turns.borrow_mut().reply.take();
        if let Some(reply) = pending {
            self.send_reply(reply);
            return 0;
        }
        if self.poll_serving() {
            return 0;
        }
        if self.resume_discovery() {
            return 0;
        }
        let Some((token, op)) = self.wire.borrow_mut().next_served() else {
            return 0;
        };
        if self.needs_discovery(&op) {
            self.turns.borrow_mut().discovering = Some((token, op));
            return 0;
        }
        self.serve_ready(token, &op);
        1
    }

    fn serve_ready(&self, token: Token, op: &Op) {
        match self.served_reply(op) {
            Reply::Ready(outcome) => {
                self.noted(op, &outcome);
                self.send_reply(Op::Done { token, outcome });
            }
            Reply::Pending(local) => {
                self.turns.borrow_mut().serving.push_back((token, local));
            }
        }
    }

    fn needs_discovery(&self, op: &Op) -> bool {
        if self.state.borrow().fixed.decls.is_some() {
            return false;
        }
        let Op::Lookup { rd, name } = op else { return false };
        if super::local(rd.0) {
            return false;
        }
        let Ok(hash) = u64::from_str_radix(name, 16) else { return false };
        self.state.borrow().decls.contains_key(&super::Hash(hash))
    }

    fn resume_discovery(&self) -> bool {
        let Some((token, op)) = self.turns.borrow_mut().discovering.take()
        else {
            return false;
        };
        let error = self.turns.borrow_mut().discovery_error.take();
        if let Some(error) = error {
            self.send_reply(Op::Done { token, outcome: Err(error) });
        } else if self.state.borrow().fixed.decls.is_some() {
            self.serve_ready(token, &op);
        } else {
            self.turns.borrow_mut().discovering = Some((token, op));
        }
        true
    }

    fn poll_discovery(&self) {
        let pending = self.turns.borrow().discovery;
        if let Some((id, part)) = pending {
            self.discovered(id, part);
            return;
        }
        if self.turns.borrow().discovering.is_none() {
            return;
        }
        let sys = self.state.borrow().fixed.sys;
        let (op, part) = sys.map_or_else(
            || (Op::Lookup { rd: ROOT, name: "sys".into() }, FixedPart::System),
            |sys| {
                (
                    Op::Lookup { rd: sys, name: "decls".into() },
                    FixedPart::Declarations,
                )
            },
        );
        match self.wire.borrow_mut().submit_owned(op) {
            Ok(id) => self.turns.borrow_mut().discovery = Some((id, part)),
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => self.discovery_failed(fault),
        }
    }

    fn discovered(&self, id: RequestId, part: FixedPart) {
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        self.turns.borrow_mut().discovery = None;
        match receipt.result {
            Ok(Out::Rd(rd)) => self.cache_fixed(part, rd),
            Err(fault) => self.discovery_failed(fault),
            Ok(_) => self.discovery_failed(Fault::Wire),
        }
    }

    fn cache_fixed(&self, part: FixedPart, rd: Rd) {
        let mut state = self.state.borrow_mut();
        match part {
            FixedPart::System => state.fixed.sys = Some(rd),
            FixedPart::Declarations => state.fixed.decls = Some(rd),
        }
    }

    fn discovery_failed(&self, fault: Fault) {
        let error = super::refused(&fault);
        self.turns.borrow_mut().discovery_error = Some(error);
        self.note_fault(fault);
    }

    fn served_reply(&self, op: &Op) -> Reply<Out> {
        let denied = matches!(op, Op::Call { api, method, .. }
            if self.composition_call(*api, *method));
        if denied {
            return Reply::err(Error::Denied);
        }
        self.submitted(super::ModuleId(0), op.clone())
    }

    /// Every op a remote asked of this Client's tree, run here and
    /// answered, and then every change on an rd a remote watches
    /// announced; how many ops were run.
    ///
    /// Called from the host's own loop and nowhere else. At any depth
    /// but zero the Host is inside a slot of its own, and a served
    /// read of a region's view inside that region's own view read is
    /// the one `RefCell` borrowed twice; both guards below make that a
    /// nothing rather than a panic. The list itself rides a `Since`
    /// the loop already makes, so serving nothing costs no message.
    ///
    /// With nobody watching or listing, the sweep walks empty maps and
    /// sends nothing, and the Host's own `emit` kept no event for it to
    /// walk in the first place: nothing crosses while nobody reads. A
    /// row that went is the one thing said whether anybody read it,
    /// a mirror row nobody watches standing for it all the same.
    pub fn serve(&self) -> usize {
        self.serve_while(|| true)
    }

    /// As [`Self::serve`], but after each op only while `more` holds.
    /// The rest is the next call's.
    pub fn serve_while(&self, mut more: impl FnMut() -> bool) -> usize {
        if self.depth.get() != 0 {
            return 0;
        }
        let Ok(wire) = self.wire.try_borrow_mut() else {
            return 0;
        };
        if wire.in_frame() {
            drop(wire);
            return self.serve_owned();
        }
        // An owned request on its way would refuse the replies below.
        drop(wire);
        if self.serves_later() {
            self.jobs.step(self);
            return self.serve_owned();
        }
        let mut next = self.wire.borrow_mut().next_served();
        self.jobs.step(self);
        let mut ran = 0;
        while let Some((token, op)) = next {
            // `ModuleId(0)` is the Client's own, which no `unload`
            // reaches, so a remote's handle outlives every Plugin.
            let outcome = self.served_op(&op);
            self.noted(&op, &outcome);
            let done = Op::Done { token, outcome };
            self.served(done);
            ran += 1;
            // One that has no room to go out is the next call's.
            let room = self.turns.borrow().reply.is_none() && more();
            next = room.then(|| self.wire.borrow_mut().next_served()).flatten();
        }
        self.announce();
        ran
    }

    fn poll_serving(&self) -> bool {
        let Some((token, local)) = self.turns.borrow_mut().serving.pop_front()
        else {
            return false;
        };
        match self.submitted(super::ModuleId(0), Op::Ask { token: local }) {
            Reply::Pending(local) => {
                self.turns.borrow_mut().serving.push_back((token, local));
                false
            }
            Reply::Ready(outcome) => {
                self.send_reply(Op::Done { token, outcome });
                true
            }
        }
    }

    /// Tell one change, once more rather than never.
    pub(super) fn told(&self, rd: Rd, kind: Kind) {
        if self.sent(Op::Changed { rd, kind }) == Err(Error::Busy) {
            self.state.borrow_mut().unsaid.push((rd, kind));
        }
    }

    fn served(&self, done: Op) {
        if self.waits_bounded() {
            self.send_reply(done);
            return;
        }
        let _ = self.wire.borrow_mut().request(done);
    }

    fn send_reply(&self, reply: Op) {
        if let Err(fault) = self.background(&reply) {
            self.turns.borrow_mut().reply = Some(reply);
            self.note_fault(fault);
        }
    }

    fn note_fault(&self, fault: Fault) {
        if fault != Fault::Kernel(Error::Busy) {
            self.turns.borrow_mut().fault = Some(fault);
        }
    }

    fn announce_owned(&self) {
        let Some(next) = self.next_announcement() else { return };
        let op = Op::Changed { rd: next.rd, kind: next.kind };
        if let Err(fault) = self.background(&op) {
            self.note_fault(fault);
            return;
        }
        match next.from {
            From::Unsaid => {
                self.state.borrow_mut().unsaid.remove(0);
            }
            From::Event(seq) => self.said.set(seq),
            From::Sweep(rd) => self.advance_sweep(rd),
        }
    }

    fn advance_sweep(&self, rd: Rd) {
        if let Some((_, previous)) = self.turns.borrow_mut().sweep.as_mut() {
            *previous = rd;
        }
    }

    fn next_announcement(&self) -> Option<Announcement> {
        let state = self.state.borrow();
        if let Some(&(rd, kind)) = state.unsaid.first() {
            return Some(Announcement { rd, kind, from: From::Unsaid });
        }
        let sweep = self.turns.borrow().sweep;
        if let Some((head, previous)) = sweep {
            return self.sweep_announcement(head, previous);
        }
        let (events, head) = state.since(self.said.get());
        if events.iter().any(|event| event.kind == Kind::Overflow) {
            self.turns.borrow_mut().sweep = Some((head, ROOT));
            return None;
        }
        let Some(event) =
            events.into_iter().find(|event| state.announces(event))
        else {
            self.said.set(head);
            return None;
        };
        Some(Announcement {
            rd: event.rd,
            kind: event.kind,
            from: From::Event(event.seq),
        })
    }

    fn sweep_announcement(
        &self,
        head: u64,
        previous: Rd,
    ) -> Option<Announcement> {
        let next = self
            .state
            .borrow()
            .remote
            .values()
            .copied()
            .filter(|rd| *rd > previous)
            .min();
        if let Some(rd) = next {
            return Some(Announcement {
                rd,
                kind: Kind::Modify,
                from: From::Sweep(rd),
            });
        }
        self.said.set(head);
        self.turns.borrow_mut().sweep = None;
        None
    }

    /// Copies made by a draft, including predictions kept after a write.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let rig = reovim_rig::Rig::new("no-draft-copies");
    /// assert_eq!(rig.host().draft_tree_copies(Rd(0)), None);
    /// ```
    #[cfg(feature = "test-counters")]
    #[must_use]
    pub fn draft_tree_copies(&self, rd: Rd) -> Option<u64> {
        let buffers = self.drafts.borrow().as_ref()?.buffers.upgrade()?;
        buffers.tree_copies(rd)
    }
}

/// The Client and remote subscribers drain the wire first. Local-only
/// Plugins use the ring the drawer already drained before their frame;
/// one cursor still numbers events from both sides.
pub(super) fn since(host: &Host, module: ModuleId, cursor: u64) -> Answer {
    let remote = module == ModuleId(0)
        || host.state.borrow().remote_watches.values().any(|m| *m == module);
    if remote {
        drain(host)?;
    }
    let s = host.state.borrow();
    let (events, cursor) = s.since(cursor);
    // The ops the server asked of this Client are not events: the
    // wire's own list is kept for [`Host::serve`], which is the one
    // thing that runs one.
    Ok(Out::Events { events, cursor, serve: Vec::new() })
}

fn drain(host: &Host) -> Result<(), Error> {
    if host.in_frame() {
        host.request_events();
        return Ok(());
    }
    // The first frame does not wait for them; the turn after it has them.
    if host.starts() {
        return Ok(());
    }
    if host.patience.bounded.get() {
        host.drain_bounded();
        return Ok(());
    }
    let drained =
        host.wire.borrow_mut().since().map_err(|f| super::refused(&f))?;
    let mut s = host.state.borrow_mut();
    for event in drained {
        s.push(event);
    }
    Ok(())
}
