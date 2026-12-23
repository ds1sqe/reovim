//! The Driver that stands for a Client: one per link.
//!
//! A remote walks to `/session/<id>/client/<cid>/self` and everything
//! under it is that Client's own tree, mirrored row by row as somebody
//! asks for it. Metadata is the mirror's and costs no message; every op
//! that acts is forwarded and the Client's answer is the truth.
//!
//! Nothing is sent from here. A slot queues its op and the queue rides
//! the answer to the Client's next `Op::Since`, which connection.rs
//! splices; what comes back is one `Op::Done` per op, in any order.

mod declarations;
mod identities;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{
    Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Info, Kind,
    ModuleId, Op, Out, Outcome, Rd, Reply, Rights, Token, Ty,
};

use crate::dispatch::mark;
use crate::kernel::{Kernel, kind_name};
use crate::log::DEBUG;
use crate::table::{Owner, ROOT};

/// Ops one link holds: made and not sent, plus sent and not answered.
/// The bound is the Driver's own (01-core-runtime.md:120-122) and it
/// counts every job, but only a job a caller waits on is refused by
/// it: past the bound a `lookup`, an `open`, a `read`, a `write` or a
/// `call` answers `Busy` and queues nothing, and that is the whole of
/// what holds a Client that answers nothing here. How long a read
/// waits for one is the Kernel's, at the caller's `Ask`.
///
/// A job nobody waits on is queued whatever the count: the link's own
/// root lookup, the `Info` of a walk whose caller is counted already,
/// the `Open`, `Watch` and `Close` a watch costs, and the `Close` of a
/// handle the Kernel has already taken. Each stands for state the
/// Kernel has moved, so dropping one would leave the Client's apart
/// from it for ever, and none of them grows without bound: a walk's
/// `Info` is one per counted op, a close is one per handle its caller
/// holds, and a watched row makes one op at a time and none while its
/// last is in flight, so a remote flipping a watch on and off queues
/// nothing.
const QUEUE: usize = 64;

/// What a caller asked for, which says how the rows answer it.
#[derive(Clone, Copy)]
enum Want {
    /// A `lookup`: the one row it found.
    One,
    /// A listing: every row, in the Client's order.
    All,
}

/// A forwarded `lookup` or `children` being turned into mirror rows,
/// one `Info` at a time.
struct Walk {
    /// The mirrored parent every row is registered under.
    at: Rd,
    want: Want,
    /// The Client's rds still to shape, the first of them asked for
    /// now.
    rest: Vec<Rd>,
    /// The rows made, in the Client's order.
    made: Vec<Rd>,
}

impl Walk {
    /// The caller's answer, once nothing is left to shape.
    fn answer(&self) -> Outcome {
        match self.want {
            Want::One => {
                self.made.first().copied().map(Out::Rd).ok_or(Error::Invalid)
            }
            Want::All => Ok(Out::Rds(self.made.clone())),
        }
    }
}

/// The one `Out` a forwarded op promises its caller. A Client may
/// answer with anything; what is not the op's own shape is no answer
/// to the op the caller ran.
#[derive(Clone, Copy)]
enum Promise {
    /// `open`: the Client's own handle.
    Handle,
    /// `read` and `call`: the bytes.
    Bytes,
    /// `write`: how many bytes were taken.
    Len,
}

/// What the proxy does with the Client's answer.
enum After {
    Walk(Walk),
    Returned(Box<identities::Returned>),
    Refresh { row: Rd, stamp: Token },
}

enum Then {
    /// `open`, `read`, `write` and `call`: the Client's outcome is the
    /// caller's, where it is the shape the op promises.
    Answer(Promise),
    /// Nobody waits: a `close`, whose handle is gone at the Kernel
    /// whatever the Client says of it.
    Drop,
    /// The one forwarded `Lookup { ROOT, "self" }`: the rd it answers
    /// is what the row already registered at `rd` stands for.
    Root {
        rd: Rd,
    },
    /// A `lookup` or a `children`: the rds it answers are mirrored
    /// under `at` before the caller sees them.
    Found {
        at: Rd,
        want: Want,
    },
    /// An `Info` the proxy asked for itself, to give the rd the walk
    /// stopped at its name and flags.
    Shape(Walk),
    /// Canonical declarations loaded before a mirror row is published.
    Declaration(Box<declarations::Loading>),
    Call(Ty),
    Parent(Box<identities::Returned>),
    ResultInfo(Box<identities::Returned>),
    Refresh {
        row: Rd,
        stamp: Token,
    },
    /// The `Open` behind a forwarded watch on the mirror row `rd`: the
    /// handle it answers is what the watch then goes out on. Nobody
    /// waits on it.
    Watching {
        rd: Rd,
    },
}

/// A mirrored rd somebody watches, and what the proxy holds at the
/// Client for it: one handle whatever the number of remotes, opened at
/// the first watcher and closed with the last. The row stands from the
/// `Open` to the `Close`, so what it wants — `n > 0` — may turn over as
/// often as a remote likes and the ops it costs are still the two.
#[derive(Default)]
struct Watched {
    /// How many remote watches the Kernel has told this Driver of,
    /// which is how many handles watch the row: the Kernel hints where
    /// a slot's own state changed and nowhere else.
    n: u32,
    /// The Client's handle, once its `open` has answered; the watch
    /// goes out behind it. `None` while that `open` is in flight,
    /// which is what says a second is not to be made.
    h: Option<Handle>,
}

/// One op the Client has not answered.
struct Job {
    /// The proxy's own token: what the `serve` list names, what the
    /// Client names again in `Op::Done`, and, for an op a caller
    /// waits on, the value the Kernel scoped its own token by. There
    /// is no second map.
    token: Token,
    /// The op to send. The rd of a `Lookup`, `Children` or `Open` is
    /// the mirror's and becomes the Client's own when the job goes
    /// out; an `Info` the proxy asked for itself names a Client rd
    /// already, and every other op names a handle, which is the
    /// Client's own by construction.
    op: Op,
    then: Then,
}

#[derive(Default)]
struct State {
    /// The Client's rd for a mirror row, which is what an op going out
    /// is written in.
    to_client: BTreeMap<Rd, Rd>,
    /// The Client's own rd for its `/self`, once it said which.
    root: Option<Rd>,
    /// The mirror row for a Client's rd, which is what tells a name
    /// the mirror already holds from one it must still shape.
    to_server: BTreeMap<Rd, Rd>,
    /// Ops made and not sent, in the order they were made.
    queue: VecDeque<Job>,
    /// Ops sent and not answered, by the token the Client names.
    waiting: BTreeMap<Token, Then>,
    /// The mirror rows a remote watches, and the Client's own handle
    /// the proxy keeps for each. A row goes when the last watcher does.
    watched: BTreeMap<Rd, Watched>,
    next: u64,
    /// The reported types needed to translate a Driver call at this boundary.
    decls: BTreeMap<Hash, Decl>,
    /// Only the latest metadata request may replace the current report.
    refresh: BTreeMap<Rd, Token>,
    /// Keep Gone while an older metadata answer could recreate its row.
    retired: BTreeSet<Rd>,
}

impl State {
    /// The next own token. One counter answers both the `serve` list
    /// and the Kernel's Pending, so a token means one thing.
    const fn token(&mut self) -> Token {
        self.next += 1;
        Token(self.next)
    }

    /// A Client's rd and its mirror row know each other.
    fn bind(&mut self, client: Rd, server: Rd) {
        self.to_client.insert(server, client);
        self.to_server.insert(client, server);
    }

    /// Ops made or sent and not answered: what [`QUEUE`] bounds.
    fn held(&self) -> usize {
        self.queue.len() + self.waiting.len()
    }

    /// The next job to go out, taken from the queue with its op in the
    /// Client's own space; `None` while the one at the front has no
    /// row for its rd yet, which leaves it queued and everything
    /// behind it with it.
    fn next_out(&mut self) -> Option<(Token, Op, Then)> {
        let Self { queue, waiting, retired, .. } = self;
        retired.retain(|rd| {
            queue.iter().any(|job| references(&job.then, *rd))
                || waiting.values().any(|then| references(then, *rd))
        });
        let front = self.queue.front()?;
        let op = match front.then {
            Then::Declaration(_) => front.op.clone(),
            _ => outgoing(self, &front.op)?,
        };
        let job = self.queue.pop_front()?;
        Some((job.token, op, job.then))
    }
}

/// The Client on one link, as the Kernel sees it.
#[derive(Default)]
pub struct Proxy {
    state: RefCell<State>,
}

impl Proxy {
    /// The Driver for the Client on this link, attached under its
    /// client rd: one row named `self`, which every name of the
    /// Client's hangs under, and the one forwarded lookup that finds
    /// it. `None` when the Kernel refuses either, which leaves the
    /// link without a `/self` and everything else as it was.
    pub(crate) fn attach(
        kernel: &Kernel,
        client: Rd,
    ) -> Option<(Rc<Self>, ModuleId)> {
        let proxy = Rc::new(Self::default());
        let driver: Rc<dyn Driver> = proxy.clone();
        let name = alloc::format!("client:{}", client.0);
        let id = kernel.attach(&name, alloc::vec![driver]).ok()?;
        let calls = kernel.calls(id);
        let root = calls.register(DriverId(0), client, Some("self")).ok()?;
        calls.report(root, Flags::READ.union(Flags::CONTAINER), &[]).ok()?;
        let mut s = proxy.state.borrow_mut();
        // The two roots are one rd on both sides, and that is the one
        // pair the mirror is born knowing: `/self` itself is found by
        // a lookup, so no constant of the Client's reaches here.
        s.bind(ROOT, ROOT);
        let token = s.token();
        let op = Op::Lookup { rd: ROOT, name: String::from("self") };
        s.queue.push_back(Job { token, op, then: Then::Root { rd: root } });
        drop(s);
        Some((proxy, id))
    }

    /// The ops to serve now, taken out of the queue in the order they
    /// were made, one `debug` line each.
    ///
    /// A job whose rd has no row in the mirror yet — only ever one
    /// made before the Client said where `/self` is — waits, and
    /// everything behind it with it, so the Client is asked in the
    /// order the callers asked.
    pub(crate) fn take_out(&self, kernel: &Kernel) -> Vec<(Token, Op)> {
        let mut out = Vec::new();
        let mut s = self.state.borrow_mut();
        while let Some((token, op, then)) = s.next_out() {
            let (at, word) = (token.0, word(&op));
            kernel.say(DEBUG, || alloc::format!("serve token={at} op={word}"));
            s.waiting.insert(token, then);
            out.push((token, op));
        }
        out
    }

    /// The Client finished an op it was asked to serve: a `lookup` and
    /// a listing are the rows the mirror makes of the rds they answer,
    /// and everything else goes up to the waiting caller as it stands.
    ///
    /// # Errors
    /// `Invalid` for a token this link was not asked about, and
    /// whatever the Kernel says of the `done` it finishes with.
    pub(crate) fn answered(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        outcome: Outcome,
    ) -> Result<(), Error> {
        let then = self.state.borrow_mut().waiting.remove(&token);
        let now = kernel.now();
        kernel.state.borrow_mut().pending.heard(id, token.0, now);
        // The line the level turns off is never formatted, so what it
        // needs of the outcome is taken and the rest left alone.
        let failed = outcome.as_ref().err().copied();
        let at = token.0;
        kernel.say(DEBUG, || {
            failed.map_or_else(
                || alloc::format!("served token={at} ok"),
                |e| alloc::format!("served token={at} err={e:?}"),
            )
        });
        match then.ok_or(Error::Invalid)? {
            Then::Drop => Ok(()),
            Then::Answer(promise) => {
                kernel.calls(id).done(token, promised(promise, outcome))
            }
            Then::Root { rd } => self.rooted(rd, &outcome),
            Then::Found { at, want } => {
                let rest = match outcome {
                    Ok(Out::Rd(rd)) => alloc::vec![rd],
                    Ok(Out::Rds(rds)) => rds,
                    // A name that went, or one that never was: what
                    // the Client says is what the caller hears.
                    other => return kernel.calls(id).done(token, other),
                };
                let walk = Walk { at, want, rest, made: Vec::new() };
                self.walk(kernel, id, token, walk)
            }
            Then::Shape(walk) => self.shaped(kernel, id, token, walk, &outcome),
            Then::Call(ty) => {
                identities::answered(self, kernel, id, token, ty, outcome)
            }
            Then::Parent(returned) => identities::parented(
                self, kernel, id, token, *returned, outcome,
            ),
            Then::ResultInfo(returned) => {
                identities::shaped(self, kernel, id, token, *returned, outcome)
            }
            Then::Refresh { row, stamp } => {
                self.refreshed(kernel, id, token, row, stamp, outcome)
            }
            Then::Declaration(loading) => declarations::answered(
                self, kernel, id, token, *loading, outcome,
            ),
            Then::Watching { rd } => {
                self.opened(token, rd, &outcome);
                Ok(())
            }
        }
    }

    /// The Client's handle for a forwarded watch: the watch goes out
    /// behind it, or, where the last remote left while the `open` was
    /// in flight, a close does and the handle is nobody's.
    fn opened(&self, token: Token, rd: Rd, outcome: &Outcome) {
        let mut s = self.state.borrow_mut();
        let Ok(Out::Handle(h)) = *outcome else {
            // Refused: the row has no handle and never will, so it
            // goes rather than standing in the way of the `Open` the
            // next watcher of this rd costs. Whoever watches it now
            // hears nothing until one of them watches again, which is
            // what a refused `open` left them before.
            s.watched.remove(&rd);
            return;
        };
        let op = held(&mut s, rd, h);
        s.queue.push_back(Job { token, op, then: Then::Drop });
    }

    /// A remote started or stopped watching the mirror row `rd`. The
    /// first watcher costs an `Open` and the `Watch` behind it and the
    /// last an `Op::Close`, which is the whole of the dropping: the
    /// Client's `close` takes the slot and its `emit` asks the slots,
    /// so no handle means no watch and there is no `on: false` to send.
    fn watching(&self, rd: Rd, on: bool) {
        let mut s = self.state.borrow_mut();
        let op = if on { first(&mut s, rd) } else { last(&mut s, rd) };
        drop(s);
        let Some(op) = op else { return };
        let then = if on { Then::Watching { rd } } else { Then::Drop };
        self.own(op, then);
    }

    /// A change the Client announced, put on the mirror row for the rd
    /// it named: the Kernel emits to whoever watches and the remote's
    /// next `Since` carries it. Two kinds are more than an event:
    /// `Gone`, the Client unregistered the rd, so the row retires with
    /// what is under it; `Create`, the Client registered a name under
    /// the rd, so the row's listing is unmarked and the next
    /// `Children` asks the Client again. An rd this mirror has no row
    /// for, and a kind none of the three takes, are one `debug` line
    /// and nothing else — a Client may say anything and none of it is
    /// believed.
    pub(crate) fn changed(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        rd: Rd,
        kind: Kind,
    ) {
        self.note_gone(rd, kind);
        let row = self.state.borrow().to_server.get(&rd).copied();
        let told = row.map(|row| match kind {
            Kind::Gone => self.retire(kernel, id, row),
            Kind::Create => unlist(kernel, id, row),
            Kind::Attrib => self.refresh(kernel, id, rd, row),
            kind => kernel.calls(id).changed(row, kind),
        });
        if matches!(told, Some(Ok(()))) {
            return;
        }
        let name = kind_name(kind);
        kernel.say(DEBUG, || {
            alloc::format!("changed rd={} kind={name} dropped", rd.0)
        });
    }

    fn note_gone(&self, rd: Rd, kind: Kind) {
        if kind != Kind::Gone {
            return;
        }
        let mut state = self.state.borrow_mut();
        let held = state.queue.iter().any(|job| references(&job.then, rd))
            || state.waiting.values().any(|then| references(then, rd));
        if held {
            state.retired.insert(rd);
        }
    }

    fn refresh(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        client: Rd,
        row: Rd,
    ) -> Result<(), Error> {
        let token = self.state.borrow_mut().token();
        kernel.calls(id).report(row, Flags::empty(), &[])?;
        self.state.borrow_mut().refresh.insert(row, token);
        self.hold(
            token,
            Op::Info { rd: client },
            Then::Refresh { row, stamp: token },
        );
        Ok(())
    }

    fn refreshed(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        row: Rd,
        stamp: Token,
        outcome: Outcome,
    ) -> Result<(), Error> {
        let after = After::Refresh { row, stamp };
        let Ok(Out::Info(info)) = outcome else {
            return declarations::completed(
                self,
                kernel,
                id,
                token,
                after,
                Err(errored(&outcome)),
            );
        };
        let client = self.state.borrow().to_client.get(&row).copied();
        let Some(client) = client else {
            return declarations::completed(
                self,
                kernel,
                id,
                token,
                after,
                Err(Error::Gone),
            );
        };
        let install = declarations::Installation::new(client, row, info, after);
        declarations::install(self, kernel, id, token, install)
    }

    /// The Client unregistered the rd behind the mirror row `row`: the
    /// row and every row under it go from the Kernel's table, with the
    /// `Gone` and `Delete` `Calls::unregister` emits, and from the
    /// mirror's own maps, so the parent lists what the Client lists
    /// and no op names the old rds again. A job still queued on one of
    /// them answers `Gone` to whoever waits on it, rather than standing
    /// at the front of the queue for a row that will never come and
    /// holding everything behind it.
    ///
    /// # Errors
    /// Whatever `Calls::unregister` says of `row`.
    fn retire(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        row: Rd,
    ) -> Result<(), Error> {
        let below = {
            let s = kernel.state.borrow();
            s.table.get(row).map(|_| s.table.subtree(row))?
        };
        let calls = kernel.calls(id);
        calls.unregister(row)?;
        for token in forget(&mut self.state.borrow_mut(), &below) {
            let _ = calls.done(token, Err(Error::Gone));
        }
        Ok(())
    }

    /// The Client's `/self`: the row the mirror was born with stands
    /// for it from here on, and every job held for want of it goes out
    /// with the next `Since`. Nobody waits on this one.
    fn rooted(&self, rd: Rd, outcome: &Outcome) -> Result<(), Error> {
        let Ok(Out::Rd(root)) = outcome else {
            return Err(Error::Invalid);
        };
        if *root == Rd::NONE {
            return Err(Error::Invalid);
        }
        let mut s = self.state.borrow_mut();
        s.root = Some(*root);
        s.bind(*root, rd);
        Ok(())
    }

    /// Whether `rd` is the Client's whole tree.
    pub(crate) fn is_root(&self, rd: Rd) -> bool {
        self.state.borrow().root == Some(rd)
    }

    /// Shape the next rd of the walk, or answer the caller with the
    /// rows. An rd the mirror already holds costs no message.
    fn walk(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        mut walk: Walk,
    ) -> Result<(), Error> {
        while let Some(server) = self.known(&walk) {
            walk.rest.remove(0);
            walk.made.push(server);
        }
        let Some(&rd) = walk.rest.first() else {
            return kernel.calls(id).done(token, walk.answer());
        };
        if rd == Rd::NONE {
            return kernel.calls(id).done(token, Err(Error::Invalid));
        }
        // Its name and flags are the Client's; the row is made when
        // they land.
        self.hold(token, Op::Info { rd }, Then::Shape(walk));
        Ok(())
    }

    /// The mirror row for the rd the walk stands at, if it has one.
    fn known(&self, walk: &Walk) -> Option<Rd> {
        let rd = walk.rest.first()?;
        self.state.borrow().to_server.get(rd).copied()
    }

    /// The name and flags of the rd the walk stopped at: one mirror
    /// row, and on with the walk.
    fn shaped(
        &self,
        kernel: &Kernel,
        id: ModuleId,
        token: Token,
        walk: Walk,
        outcome: &Outcome,
    ) -> Result<(), Error> {
        let calls = kernel.calls(id);
        let (Ok(Out::Info(info)), Some(rd)) =
            (outcome, walk.rest.first().copied())
        else {
            // The name went between the listing and the asking.
            return calls.done(token, Err(errored(outcome)));
        };
        if self.state.borrow().to_server.contains_key(&rd) {
            // Another walk made the row while this one asked for it.
            return self.walk(kernel, id, token, walk);
        }
        let install = declarations::Installation::new(
            rd,
            walk.at,
            info.clone(),
            After::Walk(walk),
        );
        declarations::install(self, kernel, id, token, install)
    }

    /// One more op on a token a caller is already waiting on: it goes
    /// behind whatever else is queued, counted with the rest and
    /// refused by nothing ([`QUEUE`]).
    fn hold(&self, token: Token, op: Op, then: Then) {
        let mut s = self.state.borrow_mut();
        s.queue.push_back(Job { token, op, then });
    }

    /// The same on a token of the proxy's own, for the ops no caller
    /// ever waits on: a watch's and a close's.
    fn own(&self, op: Op, then: Then) {
        let token = self.state.borrow_mut().token();
        self.hold(token, op, then);
    }

    /// One op for the Client and the token the caller waits on, or
    /// `Busy` past [`QUEUE`].
    fn queue<T>(&self, op: Op, then: Then) -> Reply<T> {
        let mut s = self.state.borrow_mut();
        if s.held() >= QUEUE {
            return Reply::err(Error::Busy);
        }
        let token = s.token();
        s.queue.push_back(Job { token, op, then });
        Reply::Pending(token)
    }
}

impl Driver for Proxy {
    fn lookup(&self, _: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        // An empty name is the Kernel asking for the whole listing,
        // which is `Op::Children` at the Client.
        if name.is_empty() {
            let then = Then::Found { at: rd, want: Want::All };
            return self.queue(Op::Children { rd }, then);
        }
        let op = Op::Lookup { rd, name: String::from(name) };
        self.queue(op, Then::Found { at: rd, want: Want::One })
    }

    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        // The cookie the Kernel writes into the slot is the Client's
        // own handle, so every op after this one names it already and
        // the proxy keeps one table and not two.
        self.queue(Op::Open { rd, rights }, Then::Answer(Promise::Handle))
    }

    fn read(
        &self,
        _: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let len = u32::try_from(len).unwrap_or(u32::MAX);
        let op = Op::Read { h: Handle(h), at, len };
        self.queue(op, Then::Answer(Promise::Bytes))
    }

    fn write(
        &self,
        _: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        let bytes = buf.to_vec();
        let op = Op::Write { h: Handle(h), at, bytes };
        self.queue(op, Then::Answer(Promise::Len))
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let mapped = identities::input(self, ctx, api, method, input);
        let (input, output) = match mapped {
            Ok(value) => value,
            Err(error) => return Reply::err(error),
        };
        let op = Op::Call { h: Handle(h), api, method, input };
        self.queue(op, Then::Call(output))
    }

    fn watch(&self, _: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        // The slot names an rd where the wire names a handle, so what
        // crosses is a handle of the proxy's own, one per mirrored rd
        // however many remotes hold it. The Kernel's watch does not
        // depend on what this answers, so a remote never waits for one
        // to cross: it is answered here and goes out with the Client's
        // next `Since`.
        self.watching(rd, on);
        Reply::ok(())
    }

    fn close(&self, _: &dyn Calls, h: u64) -> Reply<()> {
        // The handle is gone at the Kernel whatever the Client says,
        // so the remote is answered here and the Client hears of it
        // with the next `Since`. [`QUEUE`] does not refuse this one: a
        // close it dropped would leave a handle at the Client for ever
        // and no record of it anywhere.
        self.own(Op::Close { h: Handle(h) }, Then::Drop);
        Reply::ok(())
    }
}

/// The Client registered a name under the rd behind the mirror row
/// `row`: the listing the Kernel's table holds for it is no longer the
/// Client's, so the mark `dispatch::children` answers from goes back
/// and the next `Children` asks the Client again. The walk that
/// answers it makes a row for the name that came and finds every row
/// that stands in `to_server` (`known`), so no rd a remote holds
/// moves and no row is made twice. The one row in `to_server` that is
/// not this proxy's is the Kernel's root, which the mirror is born
/// bound to; it is nobody's to unmark.
///
/// # Errors
/// `Invalid` for a row the table no longer holds, `Denied` for one
/// that is not this proxy's.
fn unlist(kernel: &Kernel, id: ModuleId, row: Rd) -> Result<(), Error> {
    let owner = kernel.state.borrow().table.get(row)?.owner;
    if !matches!(owner, Owner::Driver { module, .. } if module == id) {
        return Err(Error::Denied);
    }
    mark(kernel, row, false);
    Ok(())
}

/// The rows `below` out of the mirror's maps, and out of the queue
/// every job that names one of them, which is the three ops that go
/// out in the mirror's rd and no other; the tokens of the callers
/// those leave waiting.
fn forget(s: &mut State, below: &[Rd]) -> Vec<Token> {
    for server in below {
        s.refresh.remove(server);
        if let Some(client) = s.to_client.remove(server) {
            s.to_server.remove(&client);
        }
    }
    let named = |job: &Job| {
        matches!(
            job.op,
            Op::Lookup { rd, .. } | Op::Children { rd } | Op::Open { rd, .. }
                if below.contains(&rd)
        )
    };
    let (stranded, kept): (Vec<Job>, Vec<Job>) =
        s.queue.drain(..).partition(named);
    s.queue = kept.into();
    stranded.iter().filter_map(|job| waited(s, job)).collect()
}

/// The token a caller waits on for a job that will never go out, or
/// none: a watch whose `open` had not gone out has no handle at the
/// Client and leaves no row here, and nobody waits on the rest.
fn waited(s: &mut State, job: &Job) -> Option<Token> {
    match job.then {
        Then::Answer(_) | Then::Found { .. } => Some(job.token),
        Then::Watching { rd } => {
            s.watched.remove(&rd);
            None
        }
        Then::Drop
        | Then::Root { .. }
        | Then::Shape(_)
        | Then::Declaration(_)
        | Then::Call(_)
        | Then::Parent(_)
        | Then::ResultInfo(_)
        | Then::Refresh { .. } => None,
    }
}

/// One watcher more on `rd`: the `Open` the row costs when it is made,
/// and nothing for any watcher after it. A row whose `open` is still
/// in flight is one of those: its `done` reads the count and needs no
/// second `Open` to find it.
fn first(s: &mut State, rd: Rd) -> Option<Op> {
    let made = !s.watched.contains_key(&rd);
    s.watched.entry(rd).or_default().n += 1;
    made.then_some(Op::Open { rd, rights: Rights::READ })
}

/// One watcher fewer on `rd`: the `Close` the last of them costs, and
/// nothing while another holds it. A row whose `open` has not answered
/// leaves no op here and stands where it is; the `done` it lands with
/// closes the handle.
fn last(s: &mut State, rd: Rd) -> Option<Op> {
    let row = s.watched.get_mut(&rd)?;
    row.n = row.n.saturating_sub(1);
    if row.n > 0 || row.h.is_none() {
        return None;
    }
    let held = s.watched.remove(&rd)?.h?;
    Some(Op::Close { h: held })
}

/// The handle a watched row's `Open` answered: the `Watch` that goes
/// out behind it, or the `Close` that makes it nobody's where the last
/// remote left while that `open` was in flight.
fn held(s: &mut State, rd: Rd, h: Handle) -> Op {
    if s.watched.get(&rd).is_none_or(|row| row.n == 0) {
        s.watched.remove(&rd);
        return Op::Close { h };
    }
    if let Some(row) = s.watched.get_mut(&rd) {
        row.h = Some(h);
    }
    Op::Watch { h, on: true }
}

/// The outcome as the op promises it: an `Err` whatever the op, every
/// op being allowed to fail, the one `Out` the shape names, and
/// `Invalid` for anything else a Client may have sent, which is no
/// answer to the op its caller ran.
fn promised(promise: Promise, outcome: Outcome) -> Outcome {
    let Ok(out) = &outcome else { return outcome };
    match (promise, out) {
        (Promise::Handle, Out::Handle(_))
        | (Promise::Bytes, Out::Bytes(_))
        | (Promise::Len, Out::Len(_)) => outcome,
        _ => Err(Error::Invalid),
    }
}

/// Publish a complete mirror row through the ordinary report authority.
fn row(
    calls: &dyn Calls,
    at: Rd,
    info: &Info,
    apis: &[Decl],
) -> Result<Rd, Error> {
    let rd = calls.register(DriverId(0), at, info.name.as_deref())?;
    if let Err(error) = calls.report(rd, info.flags, apis) {
        let _ = calls.unregister(rd);
        return Err(error);
    }
    Ok(rd)
}

/// The op as it goes out, with the mirror's rd turned into the
/// Client's own; `None` while there is no row for it yet.
fn outgoing(s: &State, op: &Op) -> Option<Op> {
    let at = |rd: &Rd| s.to_client.get(rd).copied();
    Some(match op {
        Op::Lookup { rd, name } => {
            Op::Lookup { rd: at(rd)?, name: name.clone() }
        }
        Op::Children { rd } => Op::Children { rd: at(rd)? },
        Op::Open { rd, rights } => Op::Open { rd: at(rd)?, rights: *rights },
        // An `Info` names a Client rd the Client itself gave, and the
        // rest name a handle, which is the Client's own: the cookie
        // the Kernel holds for a mirrored rd is what its `open`
        // answered.
        other => other.clone(),
    })
}

/// An answer of the wrong shape: the error it carried, or `Invalid`
/// for an `Out` that is not what the op answers.
fn errored(outcome: &Outcome) -> Error {
    outcome.as_ref().err().copied().unwrap_or(Error::Invalid)
}

/// The op in the trace's words, as dispatch says them.
const fn word(op: &Op) -> &'static str {
    match op {
        Op::Lookup { .. } => "lookup",
        Op::Children { .. } => "children",
        Op::Info { .. } => "info",
        Op::Open { .. } => "open",
        Op::Read { .. } => "read",
        Op::Write { .. } => "write",
        Op::Call { .. } => "call",
        Op::Watch { .. } => "watch",
        Op::Close { .. } => "close",
        // Nothing else is ever queued.
        _ => "op",
    }
}

fn references(then: &Then, rd: Rd) -> bool {
    match then {
        Then::Shape(walk) => walk.rest.contains(&rd),
        Then::Declaration(loading) => declarations::references(loading, rd),
        Then::Parent(returned) | Then::ResultInfo(returned) => {
            identities::references(returned, rd)
        }
        _ => false,
    }
}
