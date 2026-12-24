//! `Connect` on a fresh link is asked again while the server answers
//! that the old one is live, and for a limited time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client::{Carrier, Client, Delivery, Fault};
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
    lost: bool,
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
            _ => {
                state.requests.push(bytes.to_vec());
                let again = std::mem::replace(&mut state.lost, true);
                again.then_some(()).ok_or(Fault::Carrier)?;
                Reply::ok(Out::Bytes(b"once".to_vec()))
            }
        };
        Ok(wire::encode(seq, &Message::Reply(reply)))
    }
}

fn joined() -> Reply<Out> {
    Reply::ok(Out::Rds(vec![Rd(1), Rd(2)]))
}

impl State {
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
    let state = Rc::new(RefCell::new(State { refusal, ..State::default() }));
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
