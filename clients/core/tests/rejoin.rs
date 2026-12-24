//! `Connect` on a fresh link is asked again while the server answers
//! that the old one is live, and for a limited time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::{Carrier, Client, Completion, Delivery, Fault};
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Error, Handle, Op, Out, Rd, Reply};

const SECOND: u64 = 1_000_000_000;

thread_local!(static NOW: Cell<u64> = const { Cell::new(0) });

/// Each look at the clock is a millisecond after the last.
fn now() -> u64 {
    NOW.with(|now| {
        now.set(now.get() + 1_000_000);
        now.get()
    })
}

#[derive(Default)]
struct State {
    /// What the server says to a returning `Connect`, and how often
    /// before it takes the caller back.
    refusal: Option<(Error, u32)>,
    /// When each such `Connect` came.
    connects: Vec<u64>,
    /// Every request but the lost one, and how often it was put.
    requests: Vec<Vec<u8>>,
    pauses: u32,
    /// How many replies are yet to be lost, or broken.
    lost: u32,
    broken: bool,
}

struct Link {
    state: Rc<RefCell<State>>,
    reply: Option<Result<Vec<u8>, Fault>>,
}

impl Link {
    fn answer(&self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let mut state = self.state.borrow_mut();
        let (seq, message) = wire::decode(bytes).unwrap();
        let reply = match message {
            Message::Connect { session: None, .. } => joined(),
            Message::Connect { .. } => {
                state.connects.push(NOW.with(Cell::get));
                state.returning()
            }
            _ => return state.asked(seq, bytes),
        };
        Ok(wire::encode(seq, &Message::Reply(reply)))
    }
}

fn joined() -> Reply<Out> {
    Reply::ok(Out::Rds(vec![Rd(1), Rd(2)]))
}

impl State {
    fn asked(&mut self, seq: u64, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.requests.push(bytes.to_vec());
        if let Some(left) = self.lost.checked_sub(1) {
            self.lost = left;
            let garbled = self.broken.then(|| vec![0xff]);
            return garbled.ok_or(Fault::Carrier);
        }
        let once = Reply::ok(Out::Bytes(b"once".to_vec()));
        Ok(wire::encode(seq, &Message::Reply(once)))
    }

    fn returning(&mut self) -> Reply<Out> {
        match &mut self.refusal {
            Some((error, left)) if *left > 0 => {
                *left -= 1;
                Reply::err(*error)
            }
            _ => joined(),
        }
    }
}

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.answer(bytes)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        self.reply = Some(self.answer(&bytes));
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        self.reply.take().transpose()
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        Ok(())
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        Ok(())
    }

    fn rejoining(&mut self) {
        self.state.borrow_mut().pauses += 1;
        NOW.with(|now| now.set(now.get() + 20_000_000));
    }
}

/// The outcome of one request whose link breaks under it.
fn asked(
    refusal: Option<(Error, u32)>,
    queued: bool,
) -> (Result<Out, Fault>, Client, Rc<RefCell<State>>) {
    let state =
        Rc::new(RefCell::new(State { refusal, lost: 1, ..State::default() }));
    let link = Link { state: state.clone(), reply: None };
    let mut client =
        Client::connect(Box::new(link), b"me".to_vec(), None, now).unwrap();
    let h = Handle(7);
    if !queued {
        let reply = client.read(h, 0, 8).map(Out::Bytes);
        return (reply, client, state);
    }
    let id = client.submit_owned(Op::Read { h, at: 0, len: 8 }).unwrap();
    for _ in 0..100_000 {
        client.poll_owned();
        if let Some(receipt) = client.take_completion(id) {
            let done = receipt.result.is_ok();
            assert_eq!(receipt.delivery == Delivery::Delivered, done);
            return (receipt.result, client, state);
        }
    }
    panic!("no outcome");
}

#[test]
fn a_connect_refused_as_busy_is_asked_again_and_the_request_once_more() {
    for queued in [false, true] {
        let (reply, client, state) = asked(Some((Error::Busy, 40)), queued);
        assert_eq!(reply, Ok(Out::Bytes(b"once".to_vec())), "{queued}");
        assert!(!client.server_lost());
        let state = state.borrow();
        assert_eq!(state.connects.len(), 41, "{queued}");
        for pair in state.connects.windows(2) {
            assert!(pair[1] - pair[0] >= 20_000_000, "{queued}: no pause");
        }
        assert_eq!(state.requests.len(), 2);
        assert_eq!(state.requests[0], state.requests[1], "the same request");
        assert_eq!(state.pauses, if queued { 0 } else { 40 });
    }
}

#[test]
fn a_connect_that_stays_busy_ends_the_link_after_ten_seconds() {
    for queued in [false, true] {
        let (reply, client, state) =
            asked(Some((Error::Busy, u32::MAX)), queued);
        assert_eq!(reply, Err(Fault::Carrier), "{queued}");
        assert!(client.server_lost());
        let connects = &state.borrow().connects;
        let spent = connects[connects.len() - 1] - connects[0];
        let late = spent.abs_diff(10 * SECOND);
        assert!(late < SECOND / 10, "{queued}: {spent}");
        assert_eq!(state.borrow().requests.len(), 1, "nothing was replayed");
    }
}

#[test]
fn any_other_refusal_ends_the_link_at_once() {
    for queued in [false, true] {
        for error in [Error::Invalid, Error::Denied] {
            let (reply, client, state) = asked(Some((error, 1)), queued);
            assert_eq!(reply, Err(Fault::Carrier), "{queued}");
            assert!(client.server_lost());
            assert_eq!(state.borrow().connects.len(), 1);
        }
    }
}

const READS: [Op; 3] = [
    Op::Read { h: Handle(7), at: 0, len: 8 },
    Op::Read { h: Handle(7), at: 8, len: 8 },
    Op::Close { h: Handle(7) },
];

/// A Client whose next `lost` replies do not come, or come garbled.
fn linked(
    name: &[u8],
    lost: u32,
    garbled: bool,
) -> (Client, Rc<RefCell<State>>) {
    let state = State { lost, broken: garbled, ..State::default() };
    let state = Rc::new(RefCell::new(state));
    let link = Link { state: state.clone(), reply: None };
    let client =
        Client::connect(Box::new(link), name.to_vec(), None, now).unwrap();
    (client, state)
}

/// Three requests in the queue, the reply to the first `lost` times
/// lost, and how the queue ends.
fn broken(
    name: &[u8],
    lost: u32,
    garbled: bool,
) -> (Client, Rc<RefCell<State>>, Vec<Completion>) {
    let (mut client, state) = linked(name, lost, garbled);
    let ids = READS.map(|op| client.submit_owned(op).unwrap());
    let mut turns = 0;
    while client.owned_waiting() && turns < 100 {
        client.poll_owned();
        let returned = !state.borrow().connects.is_empty();
        if !returned && !client.server_lost() {
            assert_eq!(client.take_broken_reply(), None, "not back yet");
        }
        turns += 1;
    }
    let done = ids.map(|id| client.take_completion(id).unwrap());
    (client, state, done.into())
}

#[test]
fn a_broken_reply_in_the_queue_costs_only_its_link() {
    let (mut client, state, done) = broken(b"me", 1, true);
    for receipt in done {
        assert_eq!(receipt.result, Ok(Out::Bytes(b"once".to_vec())));
        assert_eq!(receipt.delivery, Delivery::Delivered);
    }
    let state = state.borrow();
    let asked: Vec<_> = state
        .requests
        .iter()
        .map(|bytes| wire::decode(bytes).unwrap().1)
        .collect();
    let [first, second, third] = READS.map(Message::Request);
    assert_eq!(asked, [first.clone(), first, second, third]);
    assert_eq!(state.requests[0], state.requests[1], "the same request");
    assert_eq!(state.connects.len(), 1);
    assert_eq!(client.take_broken_reply(), Some("Read"));
    assert!(client.submit_owned(Op::Info { rd: Rd(0) }).is_ok());
}

#[test]
fn a_reply_broken_twice_ends_the_link_and_says_so() {
    let (mut client, state, done) = broken(b"me", 2, true);
    assert!(client.server_lost());
    assert_eq!(state.borrow().requests.len(), 2);
    for receipt in &done {
        assert_eq!(receipt.result, Err(Fault::Carrier));
    }
    let uncertain = done.iter().map(|r| r.delivery == Delivery::Uncertain);
    assert_eq!(uncertain.collect::<Vec<_>>(), [true, false, false]);
    assert_eq!(client.take_broken_reply(), Some("Read"));
}

/// The server would take it for a new caller, and the request could take
/// effect twice.
#[test]
fn a_client_without_a_name_loses_its_server_with_the_link() {
    for garbled in [false, true] {
        let (mut client, state, done) = broken(b"", 1, garbled);
        for receipt in &done {
            assert_eq!(receipt.result, Err(Fault::Carrier), "{garbled}");
        }
        let uncertain = done.iter().map(|r| r.delivery == Delivery::Uncertain);
        assert_eq!(uncertain.collect::<Vec<_>>(), [true, false, false]);
        assert!(client.server_lost());
        assert_eq!(client.take_broken_reply(), garbled.then_some("Read"));

        let (mut waiting, asked) = linked(b"", 1, garbled);
        assert_eq!(waiting.read(Handle(7), 0, 8), Err(Fault::Carrier));
        assert!(waiting.server_lost());
        assert_eq!(waiting.take_broken_reply(), garbled.then_some("Read"));
        assert_eq!(waiting.read(Handle(7), 0, 8), Err(Fault::Carrier));
        for state in [state, asked] {
            assert_eq!(state.borrow().requests.len(), 1, "{garbled}");
            assert_eq!(state.borrow().connects.len(), 0, "{garbled}");
        }
    }
}
