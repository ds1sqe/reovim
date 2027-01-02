//! How long an ask waits for a server that says nothing.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::OnceCell;

use reovim_kernel_interface::{Hash, Method};
use reovim_text_api::{bytes, history, pages};

use super::{
    Answer, Cell, Client, Completion, Error, Fault, Handle, Host, Op, Out,
    ROOT, RefMut, Rights, refused,
};

/// How long the server may say nothing to an ask, in nanoseconds.
pub(super) const PATIENCE: u64 = 60_000_000;

/// How long it may say nothing on the slowest link.
const LONGEST: u64 = 1_000_000_000;

/// How long after it was last heard the server is taken to be there.
const FRESH: u64 = 5_000_000;

/// How long it may say nothing to a command that a person asked for.
const COMMAND: u64 = 2_000_000_000;

#[derive(Default)]
pub(super) struct Patience {
    /// Whether [`Host::bound_waits`] was asked for.
    pub(super) bounded: Cell<bool>,
    /// When the command that runs now began.
    command: Cell<Option<u64>>,
    stop: OnceCell<Box<dyn Fn() -> bool>>,
}

impl Host {
    /// From here on, no caller of this Host waits long for a server that
    /// says nothing. The events are asked for in the background; while
    /// that ask stays unanswered every other one is `Busy` at once.
    ///
    /// ```no_run
    /// # fn drive(host: &reovim_client::Host) {
    /// host.bound_waits();
    /// # }
    /// ```
    pub fn bound_waits(&self) {
        self.patience.bounded.set(true);
    }

    /// Whether an ask is `Busy` now because the server says nothing.
    /// What was refused so is told of as missed events once it speaks.
    ///
    /// ```no_run
    /// # fn drawn(host: &reovim_client::Host) {
    /// assert!(!host.silent());
    /// # }
    /// ```
    #[must_use]
    pub fn silent(&self) -> bool {
        let missed = self.turns.borrow().missed;
        self.patience.bounded.get() && (missed || self.settled(FRESH).busy())
    }

    /// Whether a `Busy` is the server's own word. It is not where the
    /// server says nothing, for as long as an ask may wait.
    pub(crate) fn speaks(&self) -> bool {
        !self.patience.bounded.get() || !self.asked().busy()
    }

    /// How long the server owes an answer already, in nanoseconds.
    ///
    /// ```no_run
    /// # fn row(host: &reovim_client::Host) {
    /// assert_eq!(host.unheard(), 0);
    /// # }
    /// ```
    #[must_use]
    pub fn unheard(&self) -> u64 {
        let wire = self.wire.borrow();
        let owes = self.patience.bounded.get() && wire.busy();
        if owes { wire.quiet() } else { 0 }
    }

    /// Whether edits or a save are on their way to a server that speaks:
    /// each turn moves them on, so the next one should come soon.
    ///
    /// ```no_run
    /// # fn wait(host: &reovim_client::Host) -> u64 {
    /// if host.sending() { 1 } else { 20 }
    /// # }
    /// ```
    #[must_use]
    pub fn sending(&self) -> bool {
        let drafts = self.drafts.borrow();
        let buffers = drafts.as_ref().and_then(|d| d.buffers.upgrade());
        self.patience.bounded.get()
            && self.unheard() < PATIENCE
            && buffers.is_some_and(|buffers| buffers.sending(self.now()))
    }

    /// Whether an ask may not be made now: in a frame, or of a silent
    /// server.
    pub(crate) fn waits(&self) -> bool {
        self.in_frame() || self.silent()
    }

    /// Whether replies to what the server asked for would wait.
    pub(super) fn serves_later(&self) -> bool {
        if !self.patience.bounded.get() {
            return false;
        }
        if self.turns.borrow().serves() {
            return true;
        }
        let asked = self.wire.borrow().has_served();
        self.settled(if asked { 0 } else { FRESH }).busy()
    }

    /// Whether a command that a person asked for runs now. Its asks wait
    /// for a silent server up to two seconds, all others do not.
    ///
    /// ```no_run
    /// # fn save(host: &reovim_client::Host) {
    /// host.commanded(true);
    /// // ... the file is written here ...
    /// host.commanded(false);
    /// # }
    /// ```
    pub fn commanded(&self, on: bool) {
        self.patience.command.set(on.then(|| self.now()));
        self.command_asks_once(on && self.patience.bounded.get());
    }

    pub(crate) fn as_command<T>(&self, run: impl FnOnce() -> T) -> T {
        if self.patience.command.get().is_some() {
            return run();
        }
        self.commanded(true);
        let done = run();
        self.commanded(false);
        done
    }

    /// `stop` is asked while a command waits and ends that with `true`.
    ///
    /// ```no_run
    /// # fn set(host: &reovim_client::Host) {
    /// host.stop_waits(|| false);
    /// # }
    /// ```
    pub fn stop_waits(&self, stop: impl Fn() -> bool + 'static) {
        let _ = self.patience.stop.set(Box::new(stop));
    }

    pub(crate) const fn waits_bounded(&self) -> bool {
        self.patience.bounded.get()
    }

    /// Whether the command that runs may wait on.
    fn may_wait(&self) -> bool {
        let Some(from) = self.patience.command.get() else { return false };
        let waited = self.now().saturating_sub(from);
        if waited.min(self.wire.borrow().quiet()) >= COMMAND {
            return false;
        }
        if self.patience.stop.get().is_some_and(|stop| stop()) {
            self.patience.command.set(None);
            return false;
        }
        true
    }

    /// One turn of the drafts' own requests, for a command that waits
    /// for them. `false` where nothing waits.
    pub(crate) fn waited_turn(&self) -> bool {
        if !self.may_wait() {
            return false;
        }
        self.wait_turn();
        let _ = self.poll_owned();
        true
    }

    /// The link for an ask that waits. What goes over it now is `Busy`
    /// where the server is silent.
    pub(super) fn asked(&self) -> RefMut<'_, Client> {
        if !self.patience.bounded.get() {
            return self.wire.borrow_mut();
        }
        let wire = self.settled(FRESH);
        if wire.busy() {
            self.turns.borrow_mut().missed = true;
        }
        wire
    }

    /// One op to the server, given up when the server falls silent on it.
    /// That is `Busy` where the op may be asked again. A call that changes
    /// something is `Cancelled` then: it may be done there all the same,
    /// and to ask it again on its handle is to ask for that answer.
    pub(super) fn sent(&self, op: Op) -> Answer {
        if let Some(answer) = self.ahead(&op) {
            return answer;
        }
        if !self.reads(&op) {
            self.changed();
        }
        let mut wire = self.asked();
        if self.gives_up(&wire) {
            drop(wire);
            let lost = match &op {
                Op::Call { .. } if !self.reads(&op) => Error::Cancelled,
                _ => Error::Busy,
            };
            return self.late(op).unwrap_or(Err(lost));
        }
        wire.request(op).map_err(|f| refused(&f))
    }

    /// `h` closed at the server, now or once it speaks.
    pub(super) fn closed(&self, h: Handle) -> Answer {
        let op = Op::Close { h };
        self.turns.borrow_mut().disowned(h);
        if self.starts() && !self.in_frame() {
            self.wire.borrow_mut().close_later(h);
            return Ok(Out::Unit);
        }
        let mut wire = self.asked();
        if self.gives_up(&wire) {
            drop(wire);
            return self.late(op).unwrap_or(Ok(Out::Unit));
        }
        let closed = wire.close(h);
        drop(wire);
        match closed {
            Err(Fault::Kernel(Error::Busy))
                if self.in_frame() || self.waits_bounded() =>
            {
                self.background(&op)
            }
            closed => closed,
        }
        .map(|()| Out::Unit)
        .map_err(|f| refused(&f))
    }

    /// Whether an ask that goes over `wire` now may be left there.
    fn gives_up(&self, wire: &Client) -> bool {
        self.patience.bounded.get() && !wire.in_frame() && !wire.busy()
    }

    /// The answer to `op`, or `None` where the server said nothing for too
    /// long. The op is done there all the same, and a change that is asked
    /// again gets the answer to the first.
    fn late(&self, op: Op) -> Option<Answer> {
        let changes = matches!(op, Op::Write { .. } | Op::Call { .. });
        let change = (changes && !self.reads(&op)).then(|| op.clone());
        let owed =
            change.as_ref().and_then(|op| self.turns.borrow_mut().owed(op));
        let sent = || self.wire.borrow_mut().submit_owned(op);
        let id = match owed.map_or_else(sent, Ok) {
            Ok(id) => id,
            Err(fault) => return Some(Err(refused(&fault))),
        };
        let take = || self.wire.borrow_mut().take_completion(id);
        let Some(receipt) = self.awaited(take) else {
            self.turns.borrow_mut().dropped(id, change);
            return None;
        };
        Some(receipt.result.map_err(|f| refused(&f)))
    }

    /// What `take` finds, or `None` where the server said nothing for too
    /// long.
    pub(crate) fn awaited(
        &self,
        take: impl Fn() -> Option<Completion>,
    ) -> Option<Completion> {
        let mut receipt = None;
        while receipt.is_none() && {
            self.wait_turn();
            self.answers() || self.may_wait()
        } {
            receipt = take();
        }
        receipt
    }

    /// The link, once all requests on their way are answered or the server
    /// said nothing for too long. A slow link gets as long as its own
    /// answers take. Not heard for longer than `fresh`, the server is asked
    /// for a word first.
    fn settled(&self, fresh: u64) -> RefMut<'_, Client> {
        if self.wire.borrow().quiet() >= fresh && !self.wire.borrow().busy() {
            let _ = self.background(&Op::Info { rd: ROOT });
        }
        let patience = self.patience();
        while self.wire.borrow().busy()
            && (self.wire.borrow().quiet() < patience || self.may_wait())
        {
            self.wait_turn();
        }
        self.wire.borrow_mut()
    }

    /// Whether the server was heard not too long ago.
    pub(crate) fn answers(&self) -> bool {
        self.wire.borrow().quiet() < self.patience()
    }

    /// How long the server may say nothing on this link.
    fn patience(&self) -> u64 {
        let took = self.turns.borrow().took;
        took.saturating_mul(4).clamp(PATIENCE, LONGEST)
    }

    /// Whether `op` changes nothing at the server. A handle that comes
    /// late is closed.
    fn reads(&self, op: &Op) -> bool {
        match op {
            Op::Lookup { .. }
            | Op::Info { .. }
            | Op::Parent { .. }
            | Op::Children { .. }
            | Op::Read { .. }
            | Op::Open { .. } => true,
            Op::Call { h, api, method, .. } => {
                let state = self.state.borrow();
                let held = state.openers.get(h).map(|(_, rights)| *rights);
                let needs = state
                    .decls
                    .get(api)
                    .map_or_else(|| of_text(*api), |decl| decl.methods.clone())
                    .into_iter()
                    .find(|known| known.number == *method)
                    .map(|known| known.right);
                [held, needs].contains(&Some(Rights::READ))
            }
            _ => false,
        }
    }
}

/// The methods by which a draft reads the server's text. No declaration of
/// them is held here, and the draft's own handle may write as well.
fn of_text(api: Hash) -> Vec<Method> {
    [bytes::decl, pages::decl, history::decl]
        .into_iter()
        .map(|decl| decl())
        .find(|decl| decl.hash() == api)
        .map_or_else(Vec::new, |decl| decl.methods)
}
