//! The tree over a `Carrier`: the ops, and the helpers above them;
//! and the Client, which is a `Tree` and the watch cursor it drains.

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::Cell;

use reovim_kernel_interface::wire::{Endpoint, Message};
use reovim_kernel_interface::{
    Decl, Error, Event, Handle, Hash, Info, Op, Out, Rd, Reply, Rights, Token,
};

use reovim_sdk::walk::Step;

use crate::Fault;

mod owned;
use owned::Owned;
pub use owned::{Completion, Delivery, FrameScope, RequestId};

/// Known to every Client; everything else is `lookup`.
pub const ROOT: Rd = Rd(0);
/// Bytes asked per `Read` in `read_all`.
const CHUNK: u32 = 64 * 1024;
/// How long, in nanoseconds, a `Connect` is asked again while the server
/// counts the link before this one as live. It hears the end of one link
/// and the start of the next on two threads, in either order.
const REJOIN: u64 = 10_000_000_000;

/// Requests on their way at one time. The server knows the last 64 answers
/// again where the link breaks, so that nothing is done twice.
const TOGETHER: usize = 64;
/// Their bytes: a socket takes them all before the first reply is read.
const TOGETHER_BYTES: usize = 64 * 1024;

/// Moves one message out and brings the next reply in. The app gives a
/// link; a test or the integrated form an in-process `Connection`.
pub trait Carrier {
    /// # Errors
    /// `Carrier` when the other end is gone.
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault>;

    /// Several messages, and the reply to each in their order, up to the
    /// first failure. By default one goes out after the other is answered.
    ///
    /// ```
    /// use reovim_client::{Carrier, Fault};
    /// struct Echo;
    /// impl Carrier for Echo {
    ///     fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
    ///         Ok(bytes.to_vec())
    ///     }
    /// }
    /// let frames = [b"a".to_vec(), b"b".to_vec()];
    /// assert_eq!(Echo.exchange_all(&frames), frames.map(Ok));
    /// ```
    fn exchange_all(
        &mut self,
        frames: &[Vec<u8>],
    ) -> Vec<Result<Vec<u8>, Fault>> {
        let mut whole = true;
        let exchanges = frames.iter().map_while(|frame| {
            let reply = whole.then(|| self.exchange(frame));
            reply.inspect(|reply| whole = reply.is_ok())
        });
        exchanges.collect()
    }

    /// Admit owned bytes without waiting or running a provider body.
    /// On refusal no bytes were sent. A successful admission has exactly
    /// one later result from [`Self::try_receive`].
    ///
    /// # Errors
    /// `Busy` on bounded queue pressure, `Unsupported` by default.
    fn send_owned(&mut self, _bytes: Vec<u8>) -> Result<(), Fault> {
        Err(Error::Unsupported.into())
    }

    /// Take at most one available transport result, without waiting.
    /// An integrated carrier may perform one owner metadata turn here.
    ///
    /// # Errors
    /// A failed admitted exchange; delivery may be uncertain.
    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        Err(Error::Unsupported.into())
    }

    /// Queue a fresh link before the next owned send, without waiting.
    /// Failure to open it is reported by that send's later result.
    ///
    /// # Errors
    /// `Unsupported` by default, or bounded queue pressure.
    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        Err(Error::Unsupported.into())
    }

    /// A fresh link to the same end, after `Carrier`. None by default.
    ///
    /// # Errors
    /// `Carrier` when there is no way back.
    fn reconnect(&mut self) -> Result<(), Fault> {
        Err(Fault::Carrier)
    }

    /// Between two `Connect` on a fresh link, while the server has not
    /// yet heard that the one before it ended. As [`Self::pause`].
    fn rejoining(&mut self) {}

    /// Between two `Op::Ask` on one token: the asker gives the machine
    /// back. The default is nothing; a link that shares a thread with
    /// whoever would answer must not spin, and must not touch its own
    /// Client, whose wire is in use while it waits.
    fn pause(&mut self) {}

    /// Give the machine back while a sent frame has no reply yet.
    fn wait(&mut self) {
        self.pause();
    }
}

/// What this link has carried since `Connect`, which only this side
/// can know: the server sees a caller's ops and not what they cost to
/// move, and nobody at the far end holds the clock this is timed on.
///
/// A reconnect's own exchanges are not here. A link that died and came
/// back is no round trip anybody asked for, and counting one would
/// make `worst_us` the story of a single reconnect ever after.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Link {
    /// Messages out, each with the one reply it brought back.
    pub messages: u64,
    pub bytes_out: u64,
    pub bytes_in: u64,
    /// The last round trip, and the worst since connect, in
    /// microseconds of the host's own clock.
    pub last_us: u64,
    pub worst_us: u64,
}

/// The tree a Client reaches: its credential, its Session and its
/// client rd, with the seven ops and the helpers above them.
///
/// The app holds this; a Plugin never sees it. A Plugin is handed
/// `Calls`, which a `Host` makes over this tree and the Client's own
/// under `/self`, and the watch cursor stays with its one reader.
pub struct Tree {
    carrier: Box<dyn Carrier>,
    endpoint: Endpoint,
    credential: Vec<u8>,
    session: Rd,
    cid: Rd,
    /// Opened here and not closed here: a mirror of the handles the
    /// Kernel holds for this caller, so whoever replaces a Plugin can
    /// close what it left behind.
    handles: Vec<Handle>,
    link: Link,
    /// The host's monotonic tick in nanoseconds, as `Host` holds one:
    /// the Tree times its own round trips and nothing else.
    clock: fn() -> u64,
    owned_busy: bool,
    /// When the last reply came, or a request went out where none was on
    /// its way.
    heard: u64,
    lost: bool,
    /// How often the link broke.
    breaks: u64,
    /// Handles to close with the next request.
    later: Vec<Handle>,
    broken_reply: Option<&'static str>,
    frame_depth: Rc<Cell<usize>>,
}

/// One connected Client: a `Tree`, the watch cursor it drains, and
/// what the server has asked this Client to serve.
pub struct Client {
    tree: Tree,
    cursor: u64,
    /// The ops of the last `Since` answers that have not been run;
    /// `Host::serve` is the only thing that takes them.
    served: Vec<(Token, Op)>,
    owned: Owned,
}

impl Client {
    /// Connect to `session`, or create a Session with `None`.
    /// Each new credential gets its own client rd in that Session.
    /// `clock` is the host's monotonic tick, which times what the link
    /// carries and is the one the Host is given.
    ///
    /// # Errors
    /// `Kernel` when the Kernel refuses, `Carrier` or `Wire` from the
    /// exchange.
    pub fn connect(
        carrier: Box<dyn Carrier>,
        credential: Vec<u8>,
        session: Option<Rd>,
        clock: fn() -> u64,
    ) -> Result<Self, Fault> {
        let tree = Tree {
            carrier,
            endpoint: Endpoint::default(),
            credential,
            session: ROOT,
            cid: ROOT,
            handles: Vec::new(),
            link: Link::default(),
            clock,
            owned_busy: false,
            heard: 0,
            lost: false,
            breaks: 0,
            later: Vec::new(),
            broken_reply: None,
            frame_depth: Rc::new(Cell::new(0)),
        };
        let mut client = Self {
            tree,
            cursor: 0,
            served: Vec::new(),
            owned: Owned::default(),
        };
        let connect = Message::Connect {
            credential: client.tree.credential.clone(),
            session,
        };
        let out = client.tree.exchange(&connect)?;
        client.tree.connected(&out)?;
        Ok(client)
    }

    /// The tree itself, for whoever makes calls on it.
    pub const fn tree(&mut self) -> &mut Tree {
        &mut self.tree
    }

    /// Exchange one request, leaving a Pending token with the caller.
    /// The Carrier may wait for its reply; this never follows Pending.
    /// Opened handles and returned serving work retain normal ownership.
    ///
    /// ```no_run
    /// use reovim_client::{Client, ROOT};
    /// use reovim_kernel_interface::Op;
    /// fn turn(client: &mut Client) -> Result<(), reovim_client::Fault> {
    ///     let reply = client.request_once(Op::Info { rd: ROOT })?;
    ///     if let reovim_kernel_interface::Reply::Pending(token) = reply {
    ///         // A later turn may send Op::Ask { token } or Op::Cancel.
    ///         let _ = token;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Errors
    /// `Kernel(Invalid)` refuses an over-bound frame without sending it.
    /// Otherwise as [`Tree::lookup`]; Ready errors remain in the reply.
    pub fn request_once(&mut self, op: Op) -> Result<Reply<Out>, Fault> {
        self.tree.blocking_allowed()?;
        if let Op::Close { h } = &op {
            self.tree.handles.retain(|open| open != h);
        }
        let mut reply = self.tree.exchanged(&Message::Request(op))?;
        if let Reply::Ready(Ok(Out::Handle(h))) = &reply {
            self.tree.handles.push(*h);
        }
        if let Reply::Ready(Ok(Out::Events { cursor, serve, .. })) = &mut reply
        {
            self.cursor = *cursor;
            self.served.extend(core::mem::take(serve));
        }
        Ok(reply)
    }

    /// Events on the watched rds since the last call; the cursor moves
    /// and the ops the server asks this Client to serve are kept for
    /// [`crate::Host::serve`], which is the only thing that runs one.
    ///
    /// # Errors
    /// As [`Tree::lookup`].
    pub fn since(&mut self) -> Result<Vec<Event>, Fault> {
        match self.tree.request(Op::Since { cursor: self.cursor })? {
            Out::Events { events, cursor, serve } => {
                self.cursor = cursor;
                self.served.extend(serve);
                Ok(events)
            }
            _ => Err(Fault::Wire),
        }
    }

    /// Whether reconnect failed.
    /// A disconnect still being recovered keeps the session available.
    ///
    /// ```no_run
    /// # fn connected(client: &reovim_client::Client) {
    /// assert!(!client.server_lost());
    /// # }
    /// ```
    #[must_use]
    pub const fn server_lost(&self) -> bool {
        self.tree.lost
    }

    pub(crate) const fn breaks(&self) -> u64 {
        self.tree.breaks
    }

    /// Take the operation whose blocking reply broke the link since the
    /// last observation. Recovery may have completed before the caller
    /// gets control back. See [`Self::server_lost`].
    ///
    /// ```no_run
    /// # fn report(client: &mut reovim_client::Client) {
    /// let _operation = client.take_broken_reply();
    /// assert_eq!(client.take_broken_reply(), None);
    /// # }
    /// ```
    pub const fn take_broken_reply(&mut self) -> Option<&'static str> {
        self.tree.broken_reply.take()
    }

    pub(crate) const fn has_served(&self) -> bool {
        !self.served.is_empty()
    }

    /// The next of what is left to serve, taken out.
    pub(crate) fn next_served(&mut self) -> Option<(Token, Op)> {
        (!self.served.is_empty()).then(|| self.served.remove(0))
    }

    pub(crate) const fn event_cursor(&self) -> u64 {
        self.cursor
    }

    pub(crate) fn owned_events(&mut self) -> Result<RequestId, Fault> {
        if !self.served.is_empty() {
            return Err(Error::Busy.into());
        }
        self.submit_owned(Op::Since { cursor: self.cursor })
    }
}

impl core::ops::Deref for Client {
    type Target = Tree;

    fn deref(&self) -> &Tree {
        &self.tree
    }
}

impl core::ops::DerefMut for Client {
    fn deref_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }
}

impl Tree {
    /// The `Connect` answer: the Session and the client rd.
    fn connected(&mut self, out: &Out) -> Result<(), Fault> {
        match out {
            Out::Rds(ids) if ids.len() == 2 => {
                (self.session, self.cid) = (ids[0], ids[1]);
                Ok(())
            }
            _ => Err(Fault::Wire),
        }
    }

    /// `/session/<id>`.
    #[must_use]
    pub const fn session(&self) -> Rd {
        self.session
    }

    /// `/session/<id>/client/<cid>`.
    #[must_use]
    pub const fn cid(&self) -> Rd {
        self.cid
    }

    /// The handles open on this caller, in the order they were
    /// opened: exactly what `close` has not been called on.
    #[must_use]
    pub fn handles(&self) -> &[Handle] {
        &self.handles
    }

    /// `load <path>`: the Module in that file, on the server's side.
    /// Not an op but a message of its own, as `unload` is.
    ///
    /// # Errors
    /// What the server says; `Unsupported` where nothing can be loaded.
    pub fn load(&mut self, path: &str) -> Result<(), Fault> {
        let load = Message::Load { path: path.into() };
        unit(&self.exchange(&load)?)
    }

    /// `unload <name>`.
    ///
    /// # Errors
    /// What the server says; `Busy` while a handle on the Module is
    /// open.
    pub fn unload(&mut self, name: &str) -> Result<(), Fault> {
        let unload = Message::Unload { name: name.into() };
        unit(&self.exchange(&unload)?)
    }

    /// What this link has carried since `Connect`.
    #[must_use]
    pub const fn link(&self) -> Link {
        self.link
    }

    /// One message out and the reply it brought back, on the clock.
    /// Every byte of this link passes here and is counted here alone.
    fn counted(&mut self, at: u64, out: usize, back: usize) {
        let spent = (self.clock)().saturating_sub(at) / 1_000;
        self.link.messages += 1;
        self.link.bytes_out += out as u64;
        self.link.bytes_in += back as u64;
        self.link.last_us = spent;
        self.link.worst_us = self.link.worst_us.max(spent);
    }

    /// Pending asks retain their token; every Ready error is terminal.
    /// Never serves Client operations while its wire is borrowed.
    fn exchange(&mut self, message: &Message) -> Result<Out, Fault> {
        let reply = self.exchanged(message)?;
        self.followed(reply)
    }

    fn followed(&mut self, mut reply: Reply<Out>) -> Result<Out, Fault> {
        while let Reply::Pending(token) = reply {
            reply = self.exchanged(&Message::Request(Op::Ask { token }))?;
            self.pause_pending(&reply);
        }
        match reply {
            Reply::Ready(result) => result.map_err(Fault::Kernel),
            Reply::Pending(_) => Err(Fault::Wire),
        }
    }

    fn pause_pending(&mut self, reply: &Reply<Out>) {
        if matches!(reply, Reply::Pending(_)) {
            self.carrier.pause();
        }
    }

    /// One wire exchange without following a pending token recursively.
    fn exchanged(&mut self, message: &Message) -> Result<Reply<Out>, Fault> {
        self.replied(alloc::vec![message.clone()])?.pop().ok_or(Fault::Wire)
    }

    /// The answer to each of `ops`, which need nothing of each other. They
    /// go out together, as many as the server can be asked for again. What
    /// fails does so alone: nobody has to ask again for what was done.
    pub(crate) fn requests(&mut self, ops: Vec<Op>) -> Vec<Result<Out, Fault>> {
        let (mut answers, mut ops) = (Vec::new(), ops.into_iter().peekable());
        while ops.peek().is_some() {
            let group = group(&mut ops, TOGETHER - self.later.len());
            self.grouped(group, &mut answers);
        }
        answers
    }

    fn grouped(
        &mut self,
        group: Vec<Message>,
        answers: &mut Vec<Result<Out, Fault>>,
    ) {
        let asked = group.len();
        match self.replied(group) {
            Ok(replies) => {
                answers.extend(replies.into_iter().map(|r| self.followed(r)));
            }
            Err(fault) => {
                answers.extend((0..asked).map(|_| Err(fault.clone())));
            }
        }
    }

    /// `h` closed at the server with the next request, whose wait it shares.
    pub(crate) fn close_later(&mut self, h: Handle) {
        self.handles.retain(|open| *open != h);
        self.later.push(h);
        if self.later.len() == TOGETHER / 2 {
            self.close_now();
        }
    }

    /// What [`Self::close_later`] left. A handle that is gone is closed.
    pub(crate) fn close_now(&mut self) {
        if !self.later.is_empty() {
            let _ = self.replied(Vec::new());
        }
    }

    /// The replies to `messages`, sent together behind what is to be closed.
    fn replied(
        &mut self,
        messages: Vec<Message>,
    ) -> Result<Vec<Reply<Out>>, Fault> {
        self.blocking_allowed()?;
        let closed = self.later.len();
        let later = self.later.iter().map(|h| Op::Close { h: *h });
        let messages: Vec<_> =
            later.map(Message::Request).chain(messages).collect();
        let (seqs, frames) = self.framed(&messages)?;
        self.later.clear();
        let at = (self.clock)();
        let answers = self.carrier.exchange_all(&frames);
        let mut replies = Vec::new();
        match self.taken(at, &seqs, &frames, answers, &mut replies) {
            Ok(()) | Err(Fault::Carrier) => {}
            Err(Fault::Wire) => {
                self.broken_reply = messages.get(replies.len()).map(operation);
            }
            Err(refused) => return Err(refused),
        }
        if replies.len() == messages.len() {
            self.heard = (self.clock)();
        } else {
            // No further traffic on a link that returned untrusted bytes.
            // Only the existing Session can replay an admitted effect.
            let recovered = self.recover(&seqs[replies.len()..]);
            self.lost = recovered.is_err();
            replies.extend(recovered.map_err(|_| Fault::Carrier)?);
        }
        Ok(replies.split_off(closed))
    }

    /// The replies in `answers`, up to the first that is none.
    fn taken(
        &mut self,
        at: u64,
        seqs: &[u64],
        frames: &[Vec<u8>],
        answers: Vec<Result<Vec<u8>, Fault>>,
        replies: &mut Vec<Reply<Out>>,
    ) -> Result<(), Fault> {
        for (n, answer) in answers.into_iter().enumerate() {
            let answer = answer?;
            self.counted(at, frames[n].len(), answer.len());
            replies.push(self.reply(seqs[n], &answer).ok_or(Fault::Wire)?);
        }
        Ok(())
    }

    /// Each message as it goes out, or none of them where one is too long.
    fn framed(
        &mut self,
        messages: &[Message],
    ) -> Result<(Vec<u64>, Vec<Vec<u8>>), Fault> {
        let framed = messages.iter().map(|m| self.endpoint.send_bounded(m));
        let framed: Vec<_> = framed.collect();
        let refused = framed.iter().find_map(|sent| sent.as_ref().err());
        let Some(refused) = refused.copied() else {
            return Ok(framed.into_iter().flatten().unzip());
        };
        for (seq, _) in framed.into_iter().flatten() {
            self.endpoint.withdraw_unsent(seq);
        }
        Err(refused.into())
    }

    fn reply(&mut self, seq: u64, bytes: &[u8]) -> Option<Reply<Out>> {
        match self.endpoint.receive(bytes)? {
            (at, Message::Reply(reply)) if at == seq => Some(reply),
            _ => None,
        }
    }

    fn blocking_allowed(&self) -> Result<(), Fault> {
        debug_assert_eq!(self.frame_depth.get(), 0, "blocking frame exchange");
        if self.owned_busy {
            return Err(Error::Busy.into());
        }
        if self.lost {
            return Err(Fault::Carrier);
        }
        Ok(())
    }

    /// The link is gone: a fresh one, `Connect` again with the same
    /// credential into the same Session, then everything unanswered
    /// again in order. A second failure is terminal, but for `Busy`:
    /// the server is then yet to hear that the old link ended.
    fn recover(&mut self, seqs: &[u64]) -> Result<Vec<Reply<Out>>, Fault> {
        self.breaks += 1;
        if !self.named() {
            return Err(Fault::Carrier);
        }
        self.carrier.reconnect()?;
        let since = (self.clock)();
        while !self.rejoined(since)? {
            self.carrier.rejoining();
        }
        let mut replies = Vec::new();
        for (seq, bytes) in self.endpoint.unanswered().to_vec() {
            let answer = self.carrier.exchange(&bytes)?;
            let reply = self.reply(seq, &answer);
            let asked = seqs.contains(&seq);
            let reply = asked.then(|| reply.ok_or(Fault::Carrier));
            replies.extend(reply.transpose()?);
        }
        Ok(replies)
    }

    /// One `Connect` as this caller, on the link opened at `since`;
    /// false while the old one lives.
    fn rejoined(&mut self, since: u64) -> Result<bool, Fault> {
        let (opening, bytes) = self.endpoint.send_bounded(&self.resume())?;
        let answer = self.carrier.exchange(&bytes)?;
        let reply = self.reply(opening, &answer);
        let waits = (self.clock)().saturating_sub(since) < REJOIN;
        match reply {
            Some(Reply::Ready(Ok(out))) => self.connected(&out).map(|()| true),
            Some(Reply::Ready(Err(Error::Busy))) if waits => Ok(false),
            _ => Err(Fault::Carrier),
        }
    }

    /// Whether the server can know this caller again on a fresh link. To
    /// it one without a name is new there, and a request put once more
    /// could take effect twice.
    const fn named(&self) -> bool {
        !self.credential.is_empty()
    }

    fn resume(&self) -> Message {
        Message::Connect {
            credential: self.credential.clone(),
            session: Some(self.session),
        }
    }

    pub(crate) fn request(&mut self, op: Op) -> Result<Out, Fault> {
        self.exchange(&Message::Request(op))
    }

    fn rd(&mut self, op: Op) -> Result<Rd, Fault> {
        match self.request(op)? {
            Out::Rd(rd) => Ok(rd),
            _ => Err(Fault::Wire),
        }
    }

    fn bytes(&mut self, op: Op) -> Result<Vec<u8>, Fault> {
        match self.request(op)? {
            Out::Bytes(bytes) => Ok(bytes),
            _ => Err(Fault::Wire),
        }
    }

    fn unit(&mut self, op: Op) -> Result<(), Fault> {
        match self.request(op)? {
            Out::Unit => Ok(()),
            _ => Err(Fault::Wire),
        }
    }

    /// # Errors
    /// `Kernel` when refused; `Carrier` or `Wire` from the exchange. So
    /// for every op below.
    pub fn lookup(&mut self, rd: Rd, name: &str) -> Result<Rd, Fault> {
        self.rd(Op::Lookup { rd, name: name.to_string() })
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn info(&mut self, rd: Rd) -> Result<Info, Fault> {
        match self.request(Op::Info { rd })? {
            Out::Info(info) => Ok(info),
            _ => Err(Fault::Wire),
        }
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn parent(&mut self, rd: Rd) -> Result<Rd, Fault> {
        self.rd(Op::Parent { rd })
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn children(&mut self, rd: Rd) -> Result<Vec<Rd>, Fault> {
        match self.request(Op::Children { rd })? {
            Out::Rds(rds) => Ok(rds),
            _ => Err(Fault::Wire),
        }
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn open(&mut self, rd: Rd, rights: Rights) -> Result<Handle, Fault> {
        match self.request(Op::Open { rd, rights })? {
            Out::Handle(h) => {
                self.handles.push(h);
                Ok(h)
            }
            _ => Err(Fault::Wire),
        }
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn read(
        &mut self,
        h: Handle,
        at: u64,
        len: u32,
    ) -> Result<Vec<u8>, Fault> {
        self.bytes(Op::Read { h, at, len })
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn write(
        &mut self,
        h: Handle,
        at: u64,
        bytes: Vec<u8>,
    ) -> Result<u32, Fault> {
        match self.request(Op::Write { h, at, bytes })? {
            Out::Len(len) => Ok(len),
            _ => Err(Fault::Wire),
        }
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn call(
        &mut self,
        h: Handle,
        api: Hash,
        method: u16,
        input: Vec<u8>,
    ) -> Result<Vec<u8>, Fault> {
        self.bytes(Op::Call { h, api, method, input })
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn watch(&mut self, h: Handle, on: bool) -> Result<(), Fault> {
        self.unit(Op::Watch { h, on })
    }

    /// # Errors
    /// As [`Self::lookup`].
    pub fn close(&mut self, h: Handle) -> Result<(), Fault> {
        self.blocking_allowed()?;
        // The Kernel drops the handle whatever it answers, and what it
        // refuses was never this caller's; either way it is not held
        // here any more.
        self.handles.retain(|open| *open != h);
        self.unit(Op::Close { h })
    }

    /// The rd `target` names, walked from the root: a path from `/`, a
    /// name under it, or `rd:<n>`, all through the one
    /// [`reovim_sdk::walk::walk`].
    ///
    /// # Errors
    /// As [`Self::lookup`], for the segment that stopped the walk.
    pub fn resolve(&mut self, target: &str) -> Result<Rd, Fault> {
        reovim_sdk::walk::walk(ROOT, target, |step| match step {
            Step::Child { rd, name } => self.lookup(rd, name),
            Step::Parent { rd } => self.parent(rd),
        })
    }

    /// Everything readable at `rd`, through a handle opened and closed
    /// here.
    ///
    /// # Errors
    /// As [`Self::lookup`].
    pub fn read_all(&mut self, rd: Rd) -> Result<Vec<u8>, Fault> {
        let h = self.open(rd, Rights::READ)?;
        let out = self.whole(h);
        self.close(h)?;
        out
    }

    /// Everything readable through `h`, from 0 until an empty `Read`.
    fn whole(&mut self, h: Handle) -> Result<Vec<u8>, Fault> {
        let mut out = Vec::new();
        let mut chunk = self.read(h, 0, CHUNK)?;
        while !chunk.is_empty() {
            out.extend_from_slice(&chunk);
            chunk = self.read(h, out.len() as u64, CHUNK)?;
        }
        Ok(out)
    }

    /// `bytes` at 0, through a handle opened and closed here.
    ///
    /// # Errors
    /// As [`Self::lookup`].
    pub fn write_all(&mut self, rd: Rd, bytes: Vec<u8>) -> Result<u32, Fault> {
        let h = self.open(rd, Rights::WRITE)?;
        let len = self.write(h, 0, bytes)?;
        self.close(h)?;
        Ok(len)
    }

    /// The declaration at `/sys/decls/<hash>`.
    ///
    /// # Errors
    /// As [`Self::lookup`]; `Kernel(Invalid)` for bytes that are not one.
    pub fn decl(&mut self, hash: Hash) -> Result<Decl, Fault> {
        let name = format!("{:016x}", hash.0);
        let rd = self.resolve(&format!("/sys/decls/{name}"))?;
        Ok(Decl::parse(&self.read_all(rd)?)?)
    }

    /// Every declaration `rd` offers, with its hash.
    ///
    /// # Errors
    /// As [`Self::decl`].
    pub fn decls(&mut self, rd: Rd) -> Result<Vec<(Hash, Decl)>, Fault> {
        let mut decls = Vec::new();
        for hash in self.info(rd)?.apis {
            decls.push((hash, self.decl(hash)?));
        }
        Ok(decls)
    }

    /// The first method named `name` among what `rd` offers, run with
    /// `input` already encoded, through a handle opened with the
    /// method's right and closed here.
    ///
    /// # Errors
    /// `Unsupported` when no api of `rd` declares that name; otherwise
    /// as [`Self::decl`].
    pub fn call_by_name(
        &mut self,
        rd: Rd,
        name: &str,
        input: Vec<u8>,
    ) -> Result<Vec<u8>, Fault> {
        let named = |(hash, decl): (Hash, Decl)| {
            decl.methods.into_iter().find(|m| m.name == name).map(|m| (hash, m))
        };
        let found = self.decls(rd)?.into_iter().find_map(named);
        let (api, method) = found.ok_or(Fault::Kernel(Error::Unsupported))?;
        let h = self.open(rd, method.right)?;
        let output = self.call(h, api, method.number, input);
        self.close(h)?;
        output
    }

    /// The name of `rd` under its parent, empty for the root.
    ///
    /// # Errors
    /// As [`Self::info`].
    pub fn name(&mut self, rd: Rd) -> Result<String, Fault> {
        Ok(self.info(rd)?.name.unwrap_or_default())
    }
}

/// The next of `ops` that go out together: at most `most`, and no more
/// bytes than a socket takes, but always one.
fn group(
    ops: &mut core::iter::Peekable<impl Iterator<Item = Op>>,
    most: usize,
) -> Vec<Message> {
    let (mut group, mut room) = (Vec::new(), TOGETHER_BYTES);
    while group.len() < most
        && let Some(op) = ops.next_if(|op| group.is_empty() || size(op) <= room)
    {
        room = room.saturating_sub(size(&op));
        group.push(Message::Request(op));
    }
    group
}

/// About as many bytes as `op` takes in a message.
const fn size(op: &Op) -> usize {
    64 + match op {
        Op::Lookup { name, .. } => name.len(),
        Op::Write { bytes, .. } => bytes.len(),
        Op::Call { input, .. } => input.len(),
        _ => 0,
    }
}

/// `Out::Unit` or a wrong shape.
const fn unit(out: &Out) -> Result<(), Fault> {
    match out {
        Out::Unit => Ok(()),
        _ => Err(Fault::Wire),
    }
}

/// A `declare!`d api's caller side runs on the tree.
impl reovim_sdk::Call for Tree {
    type Error = Fault;

    fn call(
        &mut self,
        h: Handle,
        api: Hash,
        number: u16,
        input: Vec<u8>,
    ) -> Result<Vec<u8>, Fault> {
        Self::call(self, h, api, number, input)
    }
}

/// Never include user data or credentials in a link diagnostic.
const fn operation(message: &Message) -> &'static str {
    let op = match message {
        Message::Connect { .. } => return "Connect",
        Message::Load { .. } => return "Load",
        Message::Unload { .. } => return "Unload",
        Message::Reply(_) => return "Reply",
        Message::Request(op) => op,
    };
    match op {
        Op::Lookup { .. } => "Lookup",
        Op::Open { .. } => "Open",
        Op::Read { .. } => "Read",
        Op::Write { .. } => "Write",
        Op::Call { .. } => "Call",
        Op::Watch { .. } => "Watch",
        Op::Close { .. } => "Close",
        Op::Ask { .. } => "Ask",
        Op::Cancel { .. } => "Cancel",
        Op::Since { .. } => "Since",
        Op::Info { .. } => "Info",
        Op::Parent { .. } => "Parent",
        Op::Children { .. } => "Children",
        Op::Done { .. } => "Done",
        Op::Changed { .. } => "Changed",
    }
}
