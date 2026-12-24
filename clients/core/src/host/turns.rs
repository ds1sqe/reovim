//! Frame event caches and replies retain their cursors under backpressure.

use super::{
    Error, Event, Fault, Host, Kind, Op, Out, ROOT, Rd, Reply, RequestId,
    Token, Vec, VecDeque,
};

#[derive(Default)]
pub(super) struct Turns {
    event: Option<RequestId>,
    replies: Vec<RequestId>,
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
            Ok(id) => self.turns.borrow_mut().event = Some(id),
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => self.turns.borrow_mut().fault = Some(fault),
        }
    }

    pub(super) fn poll_metadata(&self) -> Option<Fault> {
        self.poll_events();
        self.poll_reply();
        self.poll_discovery();
        self.turns.borrow().fault.clone()
    }

    fn poll_events(&self) {
        let Some(id) = self.turns.borrow().event else { return };
        let before = self.wire.borrow().event_cursor();
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        self.turns.borrow_mut().event = None;
        match receipt.result {
            Ok(Out::Events { events, .. }) => {
                self.cache_events(&events, before);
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
        }
    }

    fn poll_reply(&self) {
        let Some(id) = self.turns.borrow().replies.first().copied() else {
            return;
        };
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        self.turns.borrow_mut().replies.remove(0);
        if let Err(fault @ (Fault::Carrier | Fault::Wire)) = receipt.result {
            self.turns.borrow_mut().fault = Some(fault);
        }
    }

    fn background(&self, op: &Op) -> Result<(), Fault> {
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
        let Ok(mut wire) = self.wire.try_borrow_mut() else {
            return 0;
        };
        if wire.in_frame() {
            drop(wire);
            return self.serve_owned();
        }
        let mut next = wire.next_served();
        drop(wire);
        self.jobs.step(self);
        let mut ran = 0;
        while let Some((token, op)) = next {
            // `ModuleId(0)` is the Client's own, which no `unload`
            // reaches, so a remote's handle outlives every Plugin.
            let outcome = self.served_op(&op);
            self.noted(&op, &outcome);
            let done = Op::Done { token, outcome };
            let _ = self.wire.borrow_mut().request(done);
            ran += 1;
            next =
                more().then(|| self.wire.borrow_mut().next_served()).flatten();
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
