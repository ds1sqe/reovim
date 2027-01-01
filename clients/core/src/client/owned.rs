//! Bounded requests whose transport and Pending observation span turns.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;

use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Error, Handle, Op, Out, Reply, Token};

use super::{Client, REJOIN, Tree};
use crate::Fault;

// Every record retains at most one frame and one terminal reply, each
// bounded by MAX_FRAME_BYTES. Completed records keep their admission.
const REQUEST_LIMIT: usize = 16;

/// Nanoseconds between two `Connect` while the old link still lives.
const REJOIN_PAUSE: u64 = 20_000_000;

/// A Client-owned request identity, valid until its completion is taken.
///
/// ```no_run
/// # fn run(client: &mut reovim_client::Client) {
/// let id = client.submit_owned(reovim_kernel_interface::Op::Since {
///     cursor: 0,
/// }).unwrap();
/// client.cancel_owned(id).unwrap();
/// # }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestId(u64);

/// A frame's nonwaiting scope. In debug builds, a blocking exchange under
/// this guard fails before calling the Carrier. The guard holds no borrow.
///
/// ```no_run
/// # fn run(client: &mut reovim_client::Client) {
/// let _frame = client.frame_scope();
/// client.poll_owned();
/// # }
/// ```
pub struct FrameScope(Rc<Cell<usize>>);

impl Drop for FrameScope {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

/// What the Client can prove about delivery, independently of success.
/// Sent cancellation needs domain readback; it never proves rollback.
///
/// ```
/// use reovim_client::Delivery;
/// assert_ne!(Delivery::Withdrawn, Delivery::Uncertain);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    /// Locally withdrawn before any bytes were admitted to the link.
    Withdrawn,
    /// A terminal provider reply was observed, without cancellation.
    Delivered,
    /// Sent cancellation or transport loss; an effect may have committed.
    Uncertain,
}

/// A terminal receipt. Taking it releases one bounded request record.
/// Original sequence and Pending token survive cancellation and recovery.
///
/// ```no_run
/// # fn run(client: &mut reovim_client::Client,
/// #        id: reovim_client::RequestId) {
/// client.poll_owned();
/// if let Some(receipt) = client.take_completion(id) {
///     let _ = (receipt.sequence, receipt.token, receipt.delivery);
/// }
/// # }
/// ```
#[derive(Debug)]
pub struct Completion {
    /// Original request sequence; absent when cancelled before scheduling.
    pub sequence: Option<u64>,
    /// Last observed provider Pending token, if any.
    pub token: Option<Token>,
    /// Whether cancellation was requested before terminal observation.
    pub cancelled: bool,
    /// Delivery evidence; an uncertain effect requires owner readback.
    pub delivery: Delivery,
    /// The observed outcome, or the fault that stopped observation.
    pub result: Result<Out, Fault>,
}

struct Record {
    id: RequestId,
    queued: Option<Op>,
    sequence: Option<u64>,
    token: Option<Token>,
    cancelled: bool,
    completion: Option<Completion>,
    uncertain: bool,
    events: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Flight {
    Send,
    Receive,
    Reconnect,
    Rejoin,
    ConnectSend,
    ConnectReceive,
    ReplaySend,
    ReplayReceive,
}

struct Active {
    id: RequestId,
    seq: u64,
    bytes: Vec<u8>,
    at: u64,
    flight: Flight,
    connect: Option<(u64, Vec<u8>)>,
    /// When the fresh link opened, and when to send `Connect` again.
    rejoin: (u64, u64),
    /// The operation whose broken reply cost the link, told of once the
    /// server is back or lost.
    broken: Option<&'static str>,
    cancelling: bool,
    admitted: bool,
    back: usize,
    closing: Option<Handle>,
}

#[derive(Default)]
pub(super) struct Owned {
    next: u64,
    records: Vec<Record>,
    active: Option<Active>,
    poisoned: bool,
    fault: Option<Fault>,
    /// Whether the last reply was one more `Pending` to an `Ask`.
    again: bool,
}

impl Client {
    pub(crate) fn owned_fault(&self) -> Option<Fault> {
        self.owned.fault.clone()
    }

    pub(crate) const fn owned_poisoned(&self) -> bool {
        self.owned.poisoned
    }

    /// Whether an owned request is on its way, so that a blocking one
    /// would be refused.
    pub(crate) const fn busy(&self) -> bool {
        self.tree.owned_busy
    }

    /// How long the server has said nothing, by the Client's own clock.
    pub(crate) fn quiet(&self) -> u64 {
        (self.tree.clock)().saturating_sub(self.tree.heard)
    }

    /// Whether nothing but an ask for events is on its way.
    pub(crate) fn events_only(&self) -> bool {
        !self.owned.poisoned
            && self
                .owned
                .records
                .iter()
                .all(|record| record.events || record.completion.is_some())
    }

    /// Give the machine back while the other end answers. What can be sent
    /// is sent first: nothing would end a wait for the answer to it.
    pub(crate) fn wait_turn(&mut self) {
        if self.owned.put_off() {
            // Another Client has the answer.
            self.tree.carrier.pause();
            return;
        }
        let mut moved = true;
        while moved && self.busy() && !self.owned.waits() {
            let before = self.owned.flight();
            self.poll_owned();
            moved = self.owned.flight() != before;
        }
        if self.busy() {
            self.tree.carrier.wait();
        }
    }

    pub(crate) fn request_uncertain(&self, id: RequestId) -> bool {
        self.owned
            .records
            .iter()
            .find(|record| record.id == id)
            .is_some_and(|record| record.uncertain)
    }

    pub(crate) fn in_frame(&self) -> bool {
        self.tree.frame_depth.get() != 0
    }

    /// Fence this frame against accidentally using a blocking exchange.
    /// Nested scopes remain fenced until the last guard is dropped.
    ///
    /// ```no_run
    /// # fn run(client: &mut reovim_client::Client) {
    /// let _frame = client.frame_scope();
    /// client.poll_owned();
    /// # }
    /// ```
    #[must_use]
    pub fn frame_scope(&self) -> FrameScope {
        let depth = self.tree.frame_depth.clone();
        depth.set(depth.get() + 1);
        FrameScope(depth)
    }

    /// Whether a queued request has no answer yet. A blocking exchange
    /// is refused as `Busy` until it has one.
    ///
    /// ```
    /// use reovim_kernel_interface::Op;
    /// use reovim_sdk::walk::ROOT;
    /// let rig = reovim_rig::Rig::new("owned-waiting");
    /// let mut client = rig.client();
    /// assert!(!client.owned_waiting());
    /// client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    /// assert!(client.owned_waiting());
    /// ```
    #[must_use]
    pub const fn owned_waiting(&self) -> bool {
        self.tree.owned_busy
    }

    /// Queue an operation without sending, waiting or invoking a provider.
    /// At most 16 requests, including untaken completions, are retained.
    /// Each request and reply obeys the wire's 16 MiB frame bound.
    ///
    /// ```no_run
    /// # fn run(client: &mut reovim_client::Client) {
    /// let id = client.submit_owned(reovim_kernel_interface::Op::Info {
    ///     rd: reovim_client::ROOT,
    /// }).unwrap();
    /// client.poll_owned(); // One transport turn; never waits for a reply.
    /// let _ = client.take_completion(id);
    /// # }
    /// ```
    ///
    /// # Errors
    /// `Busy` at the record bound or after an unsettled blocking exchange,
    /// `Invalid` for an oversized frame,
    /// `Carrier` after unrecoverable transport loss.
    pub fn submit_owned(&mut self, op: Op) -> Result<RequestId, Fault> {
        if self.owned.poisoned {
            return Err(Fault::Carrier);
        }
        if self.owned.active.is_none()
            && !self.tree.endpoint.unanswered().is_empty()
        {
            return Err(Error::Busy.into());
        }
        if self.owned.records.len() == REQUEST_LIMIT {
            return Err(Error::Busy.into());
        }
        let events = matches!(op, Op::Since { .. });
        if events
            && (!self.served.is_empty()
                || self.owned.records.iter().any(|record| record.events))
        {
            return Err(Error::Busy.into());
        }
        let message = Message::Request(op);
        if wire::encode(0, &message).len() > wire::MAX_FRAME_BYTES {
            return Err(Error::Invalid.into());
        }
        let Message::Request(op) = message else { unreachable!() };
        let id = RequestId(self.owned.next);
        self.owned.next =
            self.owned.next.checked_add(1).ok_or(Error::NoSpace)?;
        self.owned.records.push(Record {
            id,
            queued: Some(op),
            sequence: None,
            token: None,
            cancelled: false,
            completion: None,
            uncertain: false,
            events,
        });
        if !self.tree.owned_busy {
            self.tree.heard = (self.tree.clock)();
        }
        self.tree.owned_busy = true;
        Ok(id)
    }

    /// Advance one send, receive, reconnect or owner metadata turn.
    /// Pending is observed on later turns, fairly among queued requests.
    /// Never calls the blocking Carrier conveniences.
    ///
    /// ```no_run
    /// # fn run(client: &mut reovim_client::Client) {
    /// client.poll_owned();
    /// # }
    /// ```
    pub fn poll_owned(&mut self) {
        self.owned.advance(&mut self.tree);
        self.tree.owned_busy = self.owned.poisoned
            || self.owned.records.iter().any(|r| r.completion.is_none());
    }

    /// Request cancellation. Unsent work is withdrawn locally; sent work
    /// retains its identity and is conservatively uncertain until readback.
    ///
    /// ```no_run
    /// # fn run(client: &mut reovim_client::Client,
    /// #        id: reovim_client::RequestId) {
    /// client.cancel_owned(id).unwrap();
    /// # }
    /// ```
    ///
    /// # Errors
    /// `Invalid` for an unknown, completed or already taken identity.
    pub fn cancel_owned(&mut self, id: RequestId) -> Result<(), Fault> {
        let record = self.owned.record_mut(id).ok_or(Error::Invalid)?;
        if record.completion.is_some() {
            return Err(Error::Invalid.into());
        }
        record.cancelled = true;
        let unsent = self.owned.active.as_ref().is_some_and(|active| {
            active.id == id && !active.admitted && active.flight == Flight::Send
        });
        if unsent {
            let active = self.owned.active.take().ok_or(Error::Invalid)?;
            self.tree.endpoint.withdraw_unsent(active.seq);
        }
        let record = self.owned.record_mut(id).ok_or(Error::Invalid)?;
        if record.sequence.is_none() || (unsent && record.token.is_none()) {
            record.finish(Err(Error::Cancelled.into()), Delivery::Withdrawn);
        }
        Ok(())
    }

    /// Take a terminal receipt once. Pending requests return `None`.
    /// Successful handles and serving work transfer through normal Client
    /// ownership before this returns, including late cancelled successes.
    ///
    /// ```no_run
    /// # fn run(client: &mut reovim_client::Client,
    /// #        id: reovim_client::RequestId) {
    /// if let Some(receipt) = client.take_completion(id) {
    ///     let _ = receipt.result;
    /// }
    /// # }
    /// ```
    pub fn take_completion(&mut self, id: RequestId) -> Option<Completion> {
        let at = self.owned.records.iter().position(|r| r.id == id)?;
        let mut receipt = self.owned.records[at].completion.take()?;
        self.owned.records.remove(at);
        self.tree.owned_busy = self.owned.poisoned
            || self.owned.records.iter().any(|r| r.completion.is_none());
        if let Ok(Out::Handle(h)) = &receipt.result {
            self.tree.handles.push(*h);
        }
        if let Ok(Out::Events { cursor, serve, .. }) = &mut receipt.result {
            self.cursor = self.cursor.max(*cursor);
            self.served.extend(core::mem::take(serve));
        }
        Some(receipt)
    }
}

impl Record {
    fn next_op(&mut self, cancelling: bool) -> Op {
        if let Some(op) = self.queued.take() {
            return op;
        }
        let token = self.token.expect("pending token");
        if cancelling { Op::Cancel { token } } else { Op::Ask { token } }
    }

    fn replied(&mut self, active: &Active, result: Result<Out, Error>) {
        let delivery = if self.cancelled {
            Delivery::Uncertain
        } else {
            Delivery::Delivered
        };
        let result = if active.cancelling {
            Err(Error::Cancelled.into())
        } else {
            result.map_err(Fault::Kernel)
        };
        self.finish(result, delivery);
    }

    fn finish(&mut self, result: Result<Out, Fault>, delivery: Delivery) {
        self.queued = None;
        self.completion = Some(Completion {
            sequence: self.sequence,
            token: self.token,
            cancelled: self.cancelled,
            delivery,
            result,
        });
    }
}

impl Owned {
    fn record_mut(&mut self, id: RequestId) -> Option<&mut Record> {
        self.records.iter_mut().find(|r| r.id == id)
    }

    fn flight(&self) -> Option<Flight> {
        self.active.as_ref().map(|active| active.flight)
    }

    /// Whether only the other end, or the clock, can move the request on.
    fn waits(&self) -> bool {
        matches!(
            self.flight(),
            Some(
                Flight::Receive
                    | Flight::Rejoin
                    | Flight::ConnectReceive
                    | Flight::ReplayReceive
            )
        )
    }

    /// Whether the next request would ask again at once for an answer that
    /// was not there just now.
    fn put_off(&self) -> bool {
        self.again
            && self.active.is_none()
            && self
                .records
                .iter()
                .all(|r| r.completion.is_some() || r.token.is_some())
    }

    fn advance(&mut self, tree: &mut Tree) {
        if self.poisoned {
            return;
        }
        let Some(mut active) = self.active.take() else {
            self.schedule(tree);
            return;
        };
        let before = active.flight;
        let result = active.turn(tree);
        if before == Flight::ConnectReceive
            && active.flight == Flight::ReplaySend
        {
            self.fault = None;
            tree.broken_reply = active.broken.take().or(tree.broken_reply);
        }
        match result {
            Ok(Some(reply)) => self.received(tree, &active, reply),
            Ok(None) => self.active = Some(active),
            Err(fault) if active.recovers(tree, &fault) => {
                active.broken = active.broken_by(&fault);
                tree.breaks += 1;
                self.fault = Some(Fault::Carrier);
                self.records.iter_mut().for_each(mark_uncertain);
                active.flight = Flight::Reconnect;
                self.active = Some(active);
            }
            Err(fault) if active.ends(tree, &fault) => {
                let broken = active.broken_by(&fault).or(active.broken);
                tree.broken_reply = broken.or(tree.broken_reply);
                // As where the Client waits: there is no second way back.
                tree.lost = true;
                self.failed(&active, &Fault::Carrier);
            }
            Err(fault) => self.failed(&active, &fault),
        }
    }

    fn schedule(&mut self, tree: &mut Tree) {
        self.again = false;
        let Some(at) = self.records.iter().position(|r| r.completion.is_none())
        else {
            return;
        };
        let mut record = self.records.remove(at);
        let cancelling = record.cancelled && record.token.is_some();
        let op = record.next_op(cancelling);
        let closing = match &op {
            Op::Close { h } => Some(*h),
            _ => None,
        };
        match tree.endpoint.send_bounded(&Message::Request(op)) {
            Ok((seq, bytes)) => {
                record.sequence.get_or_insert(seq);
                self.active = Some(Active {
                    id: record.id,
                    seq,
                    bytes,
                    at: (tree.clock)(),
                    flight: Flight::Send,
                    connect: None,
                    rejoin: (0, 0),
                    broken: None,
                    cancelling,
                    admitted: false,
                    back: 0,
                    closing,
                });
            }
            Err(error) => record.finish(Err(error.into()), Delivery::Withdrawn),
        }
        self.records.push(record);
    }

    fn received(
        &mut self,
        tree: &mut Tree,
        active: &Active,
        reply: Reply<Out>,
    ) {
        if active.flight == Flight::Receive {
            tree.counted(active.at, active.bytes.len(), active.back);
        }
        tree.heard = (tree.clock)();
        let record = self.record_mut(active.id).expect("active record");
        match reply {
            Reply::Pending(token) => {
                let before = record.token.replace(token);
                self.again = before.is_some();
            }
            Reply::Ready(result) => record.replied(active, result),
        }
    }

    fn failed(&mut self, active: &Active, fault: &Fault) {
        if matches!(fault, Fault::Carrier | Fault::Wire) {
            self.fault = Some(fault.clone());
        }
        self.poisoned = active.admitted;
        let record = self.record_mut(active.id).expect("active record");
        let delivery = if active.admitted || record.token.is_some() {
            Delivery::Uncertain
        } else {
            Delivery::Withdrawn
        };
        record.finish(Err(fault.clone()), delivery);
        if !self.poisoned {
            return;
        }
        for record in &mut self.records {
            finish_lost(record, fault);
        }
    }
}

const fn mark_uncertain(record: &mut Record) {
    if record.sequence.is_some() && record.completion.is_none() {
        record.uncertain = true;
    }
}

fn finish_lost(record: &mut Record, fault: &Fault) {
    if record.completion.is_some() {
        return;
    }
    let delivery = if record.sequence.is_some() {
        Delivery::Uncertain
    } else {
        Delivery::Withdrawn
    };
    record.finish(Err(fault.clone()), delivery);
}

const fn breaks(link: &Fault) -> bool {
    matches!(link, Fault::Carrier | Fault::Wire)
}

impl Active {
    /// Whether the request goes out again on a fresh link. Nothing more is
    /// read from one that returned bytes nobody can read.
    fn recovers(&self, tree: &Tree, fault: &Fault) -> bool {
        tree.named() && self.flight == Flight::Receive && breaks(fault)
    }

    /// Whether the server is lost: on the way back to it, or at once for
    /// a caller it would not know again.
    fn ends(&self, tree: &Tree, fault: &Fault) -> bool {
        let returning = self.admitted && self.flight != Flight::Receive;
        returning || (!tree.named() && breaks(fault))
    }

    fn broken_by(&self, fault: &Fault) -> Option<&'static str> {
        let (_, message) = wire::decode(&self.bytes)?;
        (*fault == Fault::Wire).then(|| super::operation(&message))
    }

    fn turn(&mut self, tree: &mut Tree) -> Result<Option<Reply<Out>>, Fault> {
        match self.flight {
            Flight::Send | Flight::ReplaySend => self.send(tree),
            Flight::ConnectSend => self.send_connect(tree),
            Flight::Reconnect => self.reconnect(tree),
            Flight::Rejoin => self.rejoin(tree),
            Flight::Receive | Flight::ReplayReceive => self.receive(tree),
            Flight::ConnectReceive => self.receive_connect(tree),
        }
    }

    fn send(&mut self, tree: &mut Tree) -> Result<Option<Reply<Out>>, Fault> {
        match tree.carrier.send_owned(self.bytes.clone()) {
            Ok(()) => self.sent(tree),
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => return Err(self.refused(tree, fault)),
        }
        Ok(None)
    }

    fn sent(&mut self, tree: &mut Tree) {
        if !self.admitted {
            self.at = (tree.clock)();
        }
        self.admitted = true;
        if let Some(h) = self.closing.take() {
            tree.handles.retain(|open| *open != h);
        }
        self.flight = if self.flight == Flight::Send {
            Flight::Receive
        } else {
            Flight::ReplayReceive
        };
    }

    fn refused(&self, tree: &mut Tree, fault: Fault) -> Fault {
        if !self.admitted {
            tree.endpoint.withdraw_unsent(self.seq);
        }
        fault
    }

    fn receive(
        &mut self,
        tree: &mut Tree,
    ) -> Result<Option<Reply<Out>>, Fault> {
        let Some(bytes) = tree.carrier.try_receive()? else { return Ok(None) };
        if bytes.len() > wire::MAX_FRAME_BYTES {
            return Err(Fault::Wire);
        }
        if wire::sequence(&bytes) != Some((self.seq, wire::REPLY)) {
            return Err(Fault::Wire);
        }
        self.back = bytes.len();
        match tree.endpoint.receive(&bytes) {
            Some((_, Message::Reply(reply))) => Ok(Some(reply)),
            _ => Err(Fault::Wire),
        }
    }

    fn reconnect(
        &mut self,
        tree: &mut Tree,
    ) -> Result<Option<Reply<Out>>, Fault> {
        match tree.carrier.reconnect_owned() {
            Err(Fault::Kernel(Error::Busy)) => return Ok(None),
            other => other?,
        }
        let now = (tree.clock)();
        self.rejoin = (now, now);
        self.rejoin(tree)
    }

    /// `Connect` on the fresh link, again after a pause for as long as
    /// the server is yet to hear that the old link ended.
    fn rejoin(&mut self, tree: &mut Tree) -> Result<Option<Reply<Out>>, Fault> {
        if (tree.clock)() >= self.rejoin.1 {
            self.connect = Some(tree.endpoint.send_bounded(&tree.resume())?);
            self.flight = Flight::ConnectSend;
        }
        Ok(None)
    }

    fn send_connect(
        &mut self,
        tree: &mut Tree,
    ) -> Result<Option<Reply<Out>>, Fault> {
        let (_, bytes) = self.connect.as_ref().expect("reconnect frame");
        match tree.carrier.send_owned(bytes.clone()) {
            Ok(()) => self.flight = Flight::ConnectReceive,
            Err(Fault::Kernel(Error::Busy)) => {}
            Err(fault) => return Err(fault),
        }
        Ok(None)
    }

    fn receive_connect(
        &mut self,
        tree: &mut Tree,
    ) -> Result<Option<Reply<Out>>, Fault> {
        let Some(bytes) = tree.carrier.try_receive()? else { return Ok(None) };
        if bytes.len() > wire::MAX_FRAME_BYTES {
            return Err(Fault::Wire);
        }
        let (seq, _) = self.connect.as_ref().expect("reconnect frame");
        if wire::sequence(&bytes) != Some((*seq, wire::REPLY)) {
            return Err(Fault::Wire);
        }
        let Some((_, Message::Reply(Reply::Ready(joined)))) =
            tree.endpoint.receive(&bytes)
        else {
            return Err(Fault::Carrier);
        };
        self.connect = None;
        let now = (tree.clock)();
        let waits = now.saturating_sub(self.rejoin.0) < REJOIN;
        self.flight = match joined {
            Ok(out) => {
                tree.connected(&out)?;
                Flight::ReplaySend
            }
            Err(Error::Busy) if waits => {
                self.rejoin.1 = now.saturating_add(REJOIN_PAUSE);
                Flight::Rejoin
            }
            Err(_) => return Err(Fault::Carrier),
        };
        Ok(None)
    }
}
