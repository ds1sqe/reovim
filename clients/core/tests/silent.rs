//! A server that says nothing for a while, under an editor that goes on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use reovim_client::{Calls, Carrier, Client, Fault, Host, ROOT};
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{
    Error, Handle, Hash, Kind, Op, Out, Rd, Reply, Rights, Token,
};
use reovim_sdk::{cell, ops};
use reovim_text_api::{bytes, history, pages};

const MILLI: u64 = 1_000_000;
const SYS: Rd = Rd(3);
const LOG: Rd = Rd(4);

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
}

fn now() -> u64 {
    NOW.get()
}

#[derive(Default)]
struct Server {
    silent: Cell<bool>,
    /// When it speaks again, or never.
    speaks: Cell<Option<u64>>,
    /// The milliseconds a reply takes.
    slow: Cell<u64>,
    log: RefCell<Vec<Vec<u8>>>,
    closed: Cell<bool>,
    /// When another Client answers what the server passes on to it.
    passed: Cell<u64>,
    asks: Cell<u64>,
    calls: Cell<usize>,
}

struct Link {
    server: Rc<Server>,
    replies: VecDeque<(u64, Vec<u8>)>,
}

impl Link {
    fn answer(&self, bytes: &[u8]) -> Vec<u8> {
        let (seq, message) = wire::decode(bytes).unwrap();
        if matches!(message, Message::Request(Op::Ask { .. })) {
            self.server.asks.set(self.server.asks.get() + 1);
            assert!(self.server.asks.get() < 100, "asks without a pause");
        }
        let answer = match message {
            Message::Request(Op::Children { .. } | Op::Ask { .. })
                if now() < self.server.passed.get() =>
            {
                let pending = Message::Reply(Reply::Pending(Token(1)));
                return wire::encode(seq, &pending);
            }
            Message::Connect { .. } => Ok(Out::Rds(vec![Rd(1), Rd(2)])),
            Message::Request(op) => self.done(op),
            other => panic!("{other:?}"),
        };
        wire::encode(seq, &Message::Reply(Reply::Ready(answer)))
    }

    fn done(&self, op: Op) -> Result<Out, Error> {
        Ok(match op {
            Op::Since { cursor } => {
                Out::Events { events: vec![], cursor, serve: vec![] }
            }
            Op::Lookup { rd: ROOT, name } if name == "sys" => Out::Rd(SYS),
            Op::Lookup { name, .. } if name == "self" => Out::Rd(Rd(5)),
            Op::Lookup { rd: SYS, name } if name == "log" => Out::Rd(LOG),
            Op::Open { .. } => Out::Handle(Handle(9)),
            Op::Call { .. } => {
                self.server.calls.set(self.server.calls.get() + 1);
                Out::Bytes(vec![7])
            }
            Op::Write { bytes, .. } => {
                let len = u32::try_from(bytes.len()).unwrap();
                self.server.log.borrow_mut().push(bytes);
                Out::Len(len)
            }
            Op::Close { .. } => {
                self.server.closed.set(true);
                Out::Unit
            }
            Op::Watch { .. } => Out::Unit,
            Op::Children { .. } | Op::Ask { .. } => Out::Rds(vec![LOG]),
            _ => return Err(Error::Gone),
        })
    }
}

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        assert!(!self.server.silent.get(), "waits for a silent server");
        Ok(self.answer(bytes))
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        let at = now() + self.server.slow.get() * MILLI;
        self.replies.push_back((at, self.answer(&bytes)));
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        if self.server.speaks.get().is_some_and(|at| at <= now()) {
            self.server.silent.set(false);
        }
        let due = self.replies.front().is_some_and(|(at, _)| *at <= now());
        if self.server.silent.get() || !due {
            return Ok(None);
        }
        Ok(self.replies.pop_front().map(|(_, bytes)| bytes))
    }

    fn pause(&mut self) {
        NOW.set(now() + MILLI);
    }

    /// Ends at once where a reply is there, as that of a socket does.
    fn wait(&mut self) {
        let due = self.replies.front().is_some_and(|(at, _)| *at <= now());
        if self.server.silent.get() || !due {
            self.pause();
        }
    }
}

fn editor() -> (Host, Rc<Server>) {
    let server = Rc::new(Server::default());
    let link = Link { server: server.clone(), replies: VecDeque::new() };
    let client = Client::connect(Box::new(link), vec![], None, now).unwrap();
    let host = Host::over(client, now);
    host.bound_waits();
    (host, server)
}

fn turns(host: &Host) {
    for _ in 0..20 {
        host.poll_owned();
    }
}

fn put(host: &Host, line: &str) -> Result<(), Error> {
    let log = cell::resolve(&host.own(), ROOT, "/sys/log")?;
    ops::put(&host.own(), log, line.into()).map(|_| ())
}

/// What `ask` answers, and the milliseconds it takes.
fn timed<T>(ask: impl FnOnce() -> T) -> (T, u64) {
    let from = now();
    let answer = ask();
    (answer, (now() - from) / MILLI)
}

#[test]
fn an_answer_that_is_there_is_taken_without_a_wait() {
    let (host, _server) = editor();
    let ((), took) = timed(|| {
        ops::since(&host.own(), 0).unwrap();
        assert_eq!(ops::lookup(&host.own(), ROOT, "sys"), Ok(SYS));
        put(&host, "one").unwrap();
    });
    assert_eq!(took, 0);
    // Not heard for some time, the server is asked for a word first.
    NOW.set(now() + 10 * MILLI);
    let ask = || ops::lookup(&host.own(), SYS, "x");
    assert_eq!(timed(ask), (Err(Error::Gone), 0));
}

/// It is asked for again and again, with a pause between two times.
#[test]
fn an_answer_of_another_client_is_asked_for_once_each_millisecond() {
    let (host, server) = editor();
    let ask = || timed(|| ops::children(&host.own(), SYS));
    server.passed.set(now() + 30 * MILLI);
    assert_eq!(ask(), (Ok(vec![LOG]), 30));
    // The first time without one.
    assert_eq!(server.asks.get(), 31);
    server.passed.set(now());
    assert_eq!(ask(), (Ok(vec![LOG]), 0));
}

#[test]
fn an_ask_of_a_silent_server_ends_soon_and_is_told_of_later() {
    let (host, server) = editor();
    ops::watch(&host.own(), LOG).unwrap();
    let cursor = ops::since(&host.own(), 0).unwrap().1;
    server.silent.set(true);
    let (events, took) = timed(|| ops::since(&host.own(), cursor));
    assert_eq!(events.unwrap().0, []);
    assert!((50..=60).contains(&took), "{took}");
    let asks = || {
        assert!(host.silent());
        ops::lookup(&host.own(), ROOT, "sys")
    };
    assert_eq!(timed(asks), (Err(Error::Busy), 0));

    server.silent.set(false);
    host.poll_owned();
    let (events, _) = ops::since(&host.own(), cursor).unwrap();
    let missed = |e: &&reovim_kernel_interface::Event| {
        (e.rd, e.kind) == (ROOT, Kind::Overflow)
    };
    assert_eq!(events.iter().filter(missed).count(), 1);
    assert_eq!(ops::lookup(&host.own(), ROOT, "sys"), Ok(SYS));
    assert!(!host.silent());
}

#[test]
fn a_name_found_before_is_known_while_the_server_is_silent() {
    let (host, server) = editor();
    assert_eq!(ops::lookup(&host.own(), ROOT, "sys"), Ok(SYS));
    assert_eq!(ops::lookup(&host.own(), SYS, "log"), Ok(LOG));
    server.silent.set(true);
    ops::since(&host.own(), 0).unwrap();
    assert_eq!(ops::lookup(&host.own(), SYS, "log"), Ok(LOG));
    assert_eq!(ops::lookup(&host.own(), SYS, "x"), Err(Error::Busy));
}

#[test]
fn log_lines_of_a_silent_turn_arrive_in_order() {
    let (host, server) = editor();
    put(&host, "one").unwrap();
    // The server was heard just now, so nothing tells that it stopped.
    server.silent.set(true);
    let (taken, took) = timed(|| put(&host, "two"));
    assert!(taken.is_ok() && (50..=60).contains(&took), "{took}");
    assert_eq!(timed(|| put(&host, "three")), (Ok(()), 0));
    assert_eq!(*server.log.borrow(), [b"one"]);
    server.silent.set(false);
    for _ in 0..20 {
        host.poll_owned();
    }
    let lines = server.log.borrow();
    assert_eq!(*lines, [&b"one"[..], b"two", b"three"]);
}

#[test]
fn a_slow_server_that_answers_is_waited_for() {
    let (host, server) = editor();
    put(&host, "one").unwrap();
    server.slow.set(45);
    let frame = host.wire().frame_scope();
    put(&host, "two").unwrap();
    put(&host, "three").unwrap();
    drop(frame);
    // The log's requests are on their way, one after the other.
    host.poll_owned();
    ops::since(&host.own(), 0).unwrap();
    assert_eq!(ops::lookup(&host.own(), ROOT, "sys"), Ok(SYS));
    assert!(!host.silent());
}

#[test]
fn a_command_waits_two_seconds_for_a_silent_server() {
    let (host, server) = editor();
    ops::since(&host.own(), 0).unwrap();
    server.silent.set(true);
    NOW.set(now() + 10 * MILLI);
    let ask = || timed(|| ops::lookup(&host.own(), ROOT, "sys"));
    host.commanded(true);
    let (refused, took) = ask();
    assert_eq!(refused, Err(Error::Busy));
    assert!((1990..=2000).contains(&took), "{took}");
    // What it asks after that waits no more, nor does a key.
    assert_eq!(ask(), (Err(Error::Busy), 0));
    host.commanded(false);
    assert_eq!(ask(), (Err(Error::Busy), 0));

    host.commanded(true);
    server.speaks.set(Some(now() + 1500 * MILLI));
    let (found, took) = ask();
    assert_eq!(found, Ok(SYS));
    assert!((1500..=1510).contains(&took), "{took}");
}

#[test]
fn a_stop_ends_the_wait_of_a_command() {
    let (host, server) = editor();
    let from = now();
    host.stop_waits(move || now() >= from + 300 * MILLI);
    ops::since(&host.own(), 0).unwrap();
    server.silent.set(true);
    NOW.set(now() + 10 * MILLI);
    host.commanded(true);
    let ask = || timed(|| ops::lookup(&host.own(), ROOT, "sys"));
    let (refused, took) = ask();
    assert_eq!(refused, Err(Error::Busy));
    assert!((280..=300).contains(&took), "{took}");
    assert_eq!(ask(), (Err(Error::Busy), 0));
}

#[test]
fn an_ask_on_its_way_is_given_up_when_the_server_falls_silent() {
    let (host, server) = editor();
    ops::watch(&host.own(), LOG).unwrap();
    // The server was heard just now, so nothing tells that it stopped.
    server.silent.set(true);
    let open = Op::Open { rd: LOG, rights: Rights::READ };
    let (refused, took) = timed(|| host.own().submit(open));
    assert_eq!(refused, Reply::Ready(Err(Error::Busy)));
    assert!((50..=60).contains(&took), "{took}");
    server.silent.set(false);
    for _ in 0..20 {
        host.poll_owned();
    }
    assert!(server.closed.get(), "the late handle stays open");
}

/// Each of these asks finds the server not heard lately and asks it for a
/// word first. Those answers leave room for what is sent after them.
#[test]
fn many_slow_asks_in_one_turn_leave_the_silence_noticed() {
    let (host, server) = editor();
    let own = host.own();
    let log = own.open(LOG, Rights::WRITE).unwrap();
    let ask = |_| {
        NOW.set(now() + 10 * MILLI);
        ops::lookup(&own, SYS, "x")
    };
    let answers: Vec<_> = (0..40).map(ask).collect();
    server.silent.set(true);
    NOW.set(now() + 10 * MILLI);
    // Unnoticed, the silence would hold what is no read for good.
    let (refused, took) = timed(|| ops::write(&own, log, 0, b"x".to_vec()));
    assert_eq!(refused, Err(Error::Busy));
    assert!((50..=60).contains(&took), "{took}");
    assert!(answers.iter().all(|a| *a == Err(Error::Gone)), "{answers:?}");
}

/// Nobody may ask it again, as it is done there once it arrives.
#[test]
fn a_change_a_silent_server_got_is_given_up_and_not_called_busy() {
    let (host, server) = editor();
    let h = host.own().open(SYS, Rights::WRITE).unwrap();
    server.silent.set(true);
    let call = Op::Call { h, api: Hash(1), method: 0, input: vec![] };
    let (lost, took) = timed(|| host.own().submit(call.clone()));
    assert_eq!(lost, Reply::Ready(Err(Error::Cancelled)));
    assert!((50..=60).contains(&took), "{took}");
    // Now it is known to be silent, and nothing is sent.
    let (refused, _) = timed(|| host.own().submit(call));
    assert_eq!(refused, Reply::Ready(Err(Error::Busy)));
    server.silent.set(false);
    turns(&host);
    assert_eq!(server.calls.get(), 1);
}

/// An undo goes on to read in later turns then. The handle of a draft may
/// also write, so only the method tells.
#[test]
fn a_read_of_a_text_may_be_asked_again_and_a_change_of_it_not() {
    let asked = |api, method| {
        let (host, server) = editor();
        let h = host.own().open(SYS, Rights::READ | Rights::WRITE).unwrap();
        server.silent.set(true);
        let call = Op::Call { h, api, method, input: vec![] };
        host.own().submit(call)
    };
    for (api, method) in [
        (bytes::hash(), 0),
        (bytes::hash(), 1),
        (pages::hash(), 0),
        (history::hash(), 0),
        (history::hash(), 4),
    ] {
        let lost = asked(api, method);
        assert_eq!(lost, Reply::Ready(Err(Error::Busy)), "{api:?} {method}");
    }
    let changes =
        [(bytes::hash(), 2), (history::hash(), 1), (history::hash(), 2)];
    for (api, method) in changes {
        let lost = asked(api, method);
        assert_eq!(lost, Reply::Ready(Err(Error::Cancelled)), "{method}");
    }
}

#[test]
fn a_write_asked_again_gets_the_answer_to_the_first() {
    let (host, server) = editor();
    let h = host.own().open(SYS, Rights::WRITE).unwrap();
    let write = |at, bytes: &[u8]| {
        host.own().submit(Op::Write { h, at, bytes: bytes.into() })
    };
    server.silent.set(true);
    assert_eq!(write(0, b"ab"), Reply::Ready(Err(Error::Busy)));
    assert_eq!(write(0, b"ab"), Reply::Ready(Err(Error::Busy)));
    server.silent.set(false);
    turns(&host);
    assert_eq!(write(0, b"ab"), Reply::Ready(Ok(Out::Len(2))));
    assert_eq!(server.log.borrow().len(), 1);
    assert_eq!(write(2, b"ab"), Reply::Ready(Ok(Out::Len(2))));
    assert_eq!(server.log.borrow().len(), 2);

    // Behind another write the same one is a new one.
    server.silent.set(true);
    assert_eq!(write(0, b"ab"), Reply::Ready(Err(Error::Busy)));
    server.silent.set(false);
    turns(&host);
    assert_eq!(write(0, b"cd"), Reply::Ready(Ok(Out::Len(2))));
    assert_eq!(write(0, b"ab"), Reply::Ready(Ok(Out::Len(2))));
    assert_eq!(server.log.borrow()[2..], [b"ab", b"cd", b"ab"]);
}
