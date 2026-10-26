//! Frame event caches and replies retain their cursors under backpressure.

use super::{
    Error, Event, Fault, Host, Kind, Op, Out, ROOT, Rd, RequestId, Vec,
};

#[derive(Default)]
pub(super) struct Turns {
    event: Option<RequestId>,
    replies: Vec<RequestId>,
    reply: Option<Op>,
    fault: Option<Fault>,
    sweep: Option<(u64, Rd)>,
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
        self.turns.borrow().fault.clone()
    }

    fn poll_events(&self) {
        let Some(id) = self.turns.borrow().event else { return };
        let Some(receipt) = self.wire.borrow_mut().take_completion(id) else {
            return;
        };
        self.turns.borrow_mut().event = None;
        match receipt.result {
            Ok(Out::Events { events, .. }) => self.cache_events(events),
            Err(fault) => self.turns.borrow_mut().fault = Some(fault),
            Ok(_) => self.turns.borrow_mut().fault = Some(Fault::Wire),
        }
    }

    fn cache_events(&self, events: Vec<Event>) {
        self.turns.borrow_mut().fault = None;
        let mut state = self.state.borrow_mut();
        for event in events {
            state.push(event);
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
        let Some((token, op)) = self.wire.borrow_mut().next_served() else {
            return 0;
        };
        let outcome = self.served_op(&op);
        self.noted(&op, &outcome);
        self.send_reply(Op::Done { token, outcome });
        1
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
}
