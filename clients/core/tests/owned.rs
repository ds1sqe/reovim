//! Owned sends never enter the blocking Carrier or follow Pending in a turn.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use reovim_client::{Carrier, Client, Delivery, Fault, Host, ROOT};
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Error, Handle, Op, Out, Rd, Reply, Token};

#[derive(Default)]
struct State {
    sent: Vec<Vec<u8>>,
    replies: VecDeque<Result<Vec<u8>, Fault>>,
    busy: bool,
    reconnects: usize,
    refuse_reconnect: bool,
    blocking_fault: bool,
}

struct Link(Rc<RefCell<State>>);

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        if self.0.borrow().blocking_fault {
            return Err(Fault::Carrier);
        }
        assert!(
            matches!(message, Message::Connect { .. }),
            "blocking fallback"
        );
        Ok(wire::encode(
            seq,
            &Message::Reply(Reply::ok(Out::Rds(vec![Rd(1), Rd(2)]))),
        ))
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        let mut state = self.0.borrow_mut();
        if state.busy {
            return Err(Error::Busy.into());
        }
        state.sent.push(bytes);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        self.0.borrow_mut().replies.pop_front().transpose()
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        let mut state = self.0.borrow_mut();
        state.reconnects += 1;
        if state.refuse_reconnect {
            return Err(Fault::Carrier);
        }
        Ok(())
    }
}

fn client() -> (Client, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State::default()));
    let client = Client::connect(
        Box::new(Link(state.clone())),
        b"owned".to_vec(),
        None,
        || 0,
    )
    .unwrap();
    (client, state)
}

fn send(client: &mut Client, state: &RefCell<State>) -> (u64, Message) {
    client.poll_owned();
    client.poll_owned();
    wire::decode(state.borrow().sent.last().expect("owned send")).unwrap()
}

fn reply(state: &RefCell<State>, seq: u64, reply: Reply<Out>) {
    state
        .borrow_mut()
        .replies
        .push_back(Ok(wire::encode(seq, &Message::Reply(reply))));
}

#[test]
fn a_held_reply_returns_to_the_caller_and_pending_spans_later_turns() {
    let (mut client, state) = client();
    let _frame = client.frame_scope();
    let op = Op::Read { h: Handle(3), at: 0, len: 16 };
    let id = client.submit_owned(op.clone()).unwrap();
    assert_eq!(state.borrow().sent, Vec::<Vec<u8>>::new());
    let (seq, message) = send(&mut client, &state);
    assert_eq!(message, Message::Request(op));
    client.poll_owned();
    assert!(client.take_completion(id).is_none(), "held reply did not wait");
    reply(&state, seq, Reply::Pending(Token(9)));
    client.poll_owned();
    assert!(client.take_completion(id).is_none());
    let (ask, message) = send(&mut client, &state);
    assert_eq!(message, Message::Request(Op::Ask { token: Token(9) }));
    reply(&state, ask, Reply::ok(Out::Bytes(b"ready".to_vec())));
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.sequence, Some(seq));
    assert_eq!(receipt.token, Some(Token(9)));
    assert_eq!(receipt.delivery, Delivery::Delivered);
    assert_eq!(receipt.result, Ok(Out::Bytes(b"ready".to_vec())));
    assert!(client.take_completion(id).is_none(), "completion is taken once");
}

#[test]
fn one_event_poll_owns_its_cursor_until_its_receipt_is_taken() {
    let (mut client, state) = client();
    let op = Op::Since { cursor: 0 };
    let id = client.submit_owned(op.clone()).unwrap();
    assert_eq!(client.submit_owned(op.clone()), Err(Error::Busy.into()));
    let (seq, _) = send(&mut client, &state);
    reply(
        &state,
        seq,
        Reply::ok(Out::Events {
            events: Vec::new(),
            cursor: 7,
            serve: Vec::new(),
        }),
    );
    client.poll_owned();
    assert_eq!(client.submit_owned(op), Err(Error::Busy.into()));
    assert_eq!(
        client.take_completion(id).unwrap().result,
        Ok(Out::Events { events: Vec::new(), cursor: 7, serve: Vec::new() })
    );
    client.submit_owned(Op::Since { cursor: 7 }).unwrap();
}

#[test]
fn pending_observation_does_not_starve_a_second_request() {
    let (mut client, state) = client();
    let first = client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    let second = client.submit_owned(Op::Parent { rd: Rd(3) }).unwrap();
    let (seq, _) = send(&mut client, &state);
    reply(&state, seq, Reply::Pending(Token(9)));
    client.poll_owned();
    let (seq, message) = send(&mut client, &state);
    assert_eq!(message, Message::Request(Op::Parent { rd: Rd(3) }));
    reply(&state, seq, Reply::ok(Out::Rd(ROOT)));
    client.poll_owned();
    assert_eq!(
        client.take_completion(second).unwrap().result,
        Ok(Out::Rd(ROOT))
    );
    assert!(client.take_completion(first).is_none());
}

#[test]
fn cancellation_before_admission_withdraws_without_sending() {
    let (mut client, state) = client();
    let id = client
        .submit_owned(Op::Write {
            h: Handle(3),
            at: 0,
            bytes: b"local".to_vec(),
        })
        .unwrap();
    state.borrow_mut().busy = true;
    client.poll_owned();
    client.poll_owned();
    client.cancel_owned(id).unwrap();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.delivery, Delivery::Withdrawn);
    assert_eq!(receipt.result, Err(Error::Cancelled.into()));
    assert_eq!(state.borrow().sent, Vec::<Vec<u8>>::new());
    state.borrow_mut().busy = false;
    let next = client.submit_owned(Op::Parent { rd: Rd(3) }).unwrap();
    let (seq, _) = send(&mut client, &state);
    reply(&state, seq, Reply::ok(Out::Rd(ROOT)));
    client.poll_owned();
    assert_eq!(client.take_completion(next).unwrap().result, Ok(Out::Rd(ROOT)));
}

#[test]
fn cancelling_an_unsent_ask_does_not_withdraw_the_delivered_operation() {
    let (mut client, state) = client();
    let id =
        client.submit_owned(Op::Read { h: Handle(3), at: 0, len: 1 }).unwrap();
    let (original, _) = send(&mut client, &state);
    reply(&state, original, Reply::Pending(Token(9)));
    client.poll_owned();
    client.poll_owned(); // Ask is encoded but not admitted.
    client.cancel_owned(id).unwrap();
    assert!(client.take_completion(id).is_none());
    let (seq, message) = send(&mut client, &state);
    assert_eq!(message, Message::Request(Op::Cancel { token: Token(9) }));
    reply(&state, seq, Reply::ok(Out::Unit));
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.sequence, Some(original));
    assert_eq!(receipt.token, Some(Token(9)));
    assert!(receipt.cancelled);
    assert_eq!(receipt.delivery, Delivery::Uncertain);
    assert_eq!(receipt.result, Err(Error::Cancelled.into()));
}

#[test]
fn late_cancel_retains_the_success_instead_of_claiming_rollback() {
    let (mut client, state) = client();
    let id = client
        .submit_owned(Op::Write {
            h: Handle(3),
            at: 0,
            bytes: b"accepted".to_vec(),
        })
        .unwrap();
    let (seq, _) = send(&mut client, &state);
    client.cancel_owned(id).unwrap();
    reply(&state, seq, Reply::ok(Out::Len(8)));
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.delivery, Delivery::Uncertain);
    assert!(receipt.cancelled);
    assert_eq!(receipt.result, Ok(Out::Len(8)));
}

#[test]
fn reconnect_replays_the_exact_encoded_sequence_before_new_work() {
    let (mut client, state) = client();
    let id = client
        .submit_owned(Op::Write {
            h: Handle(3),
            at: 0,
            bytes: b"once".to_vec(),
        })
        .unwrap();
    let (seq, _) = send(&mut client, &state);
    let original = state.borrow().sent.last().unwrap().clone();
    state.borrow_mut().replies.push_back(Err(Fault::Carrier));
    client.poll_owned(); // Loss, without a blocking reconnect.
    assert!(!client.server_lost());
    client.poll_owned(); // Queue reconnect and encode Connect.
    client.poll_owned(); // Send Connect.
    let (connect, message) =
        wire::decode(state.borrow().sent.last().unwrap()).unwrap();
    assert!(matches!(message, Message::Connect { session: Some(Rd(1)), .. }));
    assert!(connect > seq);
    reply(&state, connect, Reply::ok(Out::Rds(vec![Rd(1), Rd(2)])));
    client.poll_owned(); // Observe Connect.
    client.poll_owned(); // Replay the original encoded frame.
    assert_eq!(state.borrow().sent.last(), Some(&original));
    assert_eq!(state.borrow().reconnects, 1);
    reply(&state, seq, Reply::ok(Out::Len(4)));
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.sequence, Some(seq));
    assert_eq!(receipt.result, Ok(Out::Len(4)));
}

#[test]
fn unrecoverable_loss_keeps_an_uncertain_receipt_and_refuses_new_work() {
    let (mut client, state) = client();
    let id = client
        .submit_owned(Op::Write {
            h: Handle(3),
            at: 0,
            bytes: b"uncertain".to_vec(),
        })
        .unwrap();
    let (seq, _) = send(&mut client, &state);
    state.borrow_mut().refuse_reconnect = true;
    state.borrow_mut().replies.push_back(Err(Fault::Carrier));
    client.poll_owned();
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.sequence, Some(seq));
    assert_eq!(receipt.delivery, Delivery::Uncertain);
    assert_eq!(receipt.result, Err(Fault::Carrier));
    assert!(client.server_lost());
    assert_eq!(client.submit_owned(Op::Info { rd: ROOT }), Err(Fault::Carrier));
    assert_eq!(client.info(ROOT), Err(Error::Busy.into()));
}

#[test]
fn terminal_errors_are_not_polled_again_and_admission_includes_completions() {
    let (mut client, state) = client();
    let id = client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    let (seq, _) = send(&mut client, &state);
    reply(&state, seq, Reply::err(Error::Busy));
    client.poll_owned();
    for _ in 1..16 {
        client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    }
    assert_eq!(
        client.submit_owned(Op::Info { rd: ROOT }),
        Err(Error::Busy.into())
    );
    assert_eq!(
        client.take_completion(id).unwrap().result,
        Err(Error::Busy.into())
    );
    assert!(client.submit_owned(Op::Info { rd: ROOT }).is_ok());
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "blocking frame exchange")]
fn a_frame_scope_refuses_blocking_fallback_before_the_carrier() {
    let (mut client, _) = client();
    let _frame = client.frame_scope();
    let _ = client.info(ROOT);
}

#[test]
fn refused_blocking_and_withdrawn_owned_closes_preserve_handle_ownership() {
    let (mut client, state) = client();
    let h = Handle(3);
    let opened = client
        .submit_owned(Op::Open {
            rd: Rd(4),
            rights: reovim_kernel_interface::Rights::READ,
        })
        .unwrap();
    let (seq, _) = send(&mut client, &state);
    reply(&state, seq, Reply::ok(Out::Handle(h)));
    client.poll_owned();
    client.take_completion(opened).unwrap();
    assert_eq!(client.handles(), [h]);
    let closed = client.submit_owned(Op::Close { h }).unwrap();
    assert_eq!(client.close(h), Err(Error::Busy.into()));
    assert_eq!(client.request_once(Op::Close { h }), Err(Error::Busy.into()));
    client.poll_owned(); // Encoded, still unsent.
    client.cancel_owned(closed).unwrap();
    assert_eq!(
        client.take_completion(closed).unwrap().delivery,
        Delivery::Withdrawn
    );
    assert_eq!(client.handles(), [h]);
}

#[test]
fn a_wrong_sequence_is_replayed_and_never_retried_as_new_work() {
    let (mut client, state) = client();
    let id = client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    let (seq, _) = send(&mut client, &state);
    let original = state.borrow().sent.last().unwrap().clone();
    reply(&state, seq + 1, Reply::ok(Out::Unit));
    client.poll_owned();
    client.poll_owned(); // Queue reconnect and encode Connect.
    client.poll_owned(); // Send Connect.
    let (connect, _) =
        wire::decode(state.borrow().sent.last().unwrap()).unwrap();
    reply(&state, connect, Reply::ok(Out::Rds(vec![Rd(1), Rd(2)])));
    client.poll_owned(); // Observe Connect.
    client.poll_owned(); // Replay the original encoded frame.
    assert_eq!(state.borrow().sent.last(), Some(&original));
    assert_eq!(state.borrow().reconnects, 1);
    reply(&state, seq + 1, Reply::ok(Out::Unit));
    client.poll_owned();
    let receipt = client.take_completion(id).unwrap();
    assert_eq!(receipt.sequence, Some(seq));
    assert_eq!(receipt.delivery, Delivery::Uncertain);
    assert_eq!(receipt.result, Err(Fault::Carrier));
    assert!(client.server_lost());
    assert_eq!(client.submit_owned(Op::Info { rd: ROOT }), Err(Fault::Carrier));
}

#[test]
fn an_oversized_owned_request_is_refused_before_consuming_a_record() {
    let (mut client, state) = client();
    assert_eq!(
        client.submit_owned(Op::Write {
            h: Handle(3),
            at: 0,
            bytes: vec![0; wire::MAX_FRAME_BYTES],
        }),
        Err(Error::Invalid.into())
    );
    let id = client.submit_owned(Op::Info { rd: ROOT }).unwrap();
    let (seq, _) = send(&mut client, &state);
    assert_eq!(seq, 1, "only bootstrap Connect consumed a sequence");
    reply(&state, seq, Reply::err(Error::Invalid));
    client.poll_owned();
    assert_eq!(
        client.take_completion(id).unwrap().result,
        Err(Error::Invalid.into())
    );
}

#[test]
fn an_uncertain_blocking_exchange_cannot_be_replaced_by_a_new_owned_sequence() {
    let (mut client, state) = client();
    state.borrow_mut().blocking_fault = true;
    assert_eq!(client.info(ROOT), Err(Fault::Carrier));
    assert_eq!(
        client.submit_owned(Op::Info { rd: ROOT }),
        Err(Error::Busy.into())
    );
    assert_eq!(state.borrow().sent, Vec::<Vec<u8>>::new());
}

#[test]
fn the_frame_owner_observes_link_loss_and_recovery_without_losing_the_request()
{
    let (client, state) = client();
    let host = Host::over(client, || 0);
    let id = host
        .wire()
        .submit_owned(Op::Read { h: Handle(3), at: 0, len: 16 })
        .unwrap();
    assert_eq!(host.poll_owned(), None);
    assert_eq!(host.poll_owned(), None);
    let original = state.borrow().sent.last().unwrap().clone();
    let (seq, _) = wire::decode(&original).unwrap();
    state.borrow_mut().replies.push_back(Err(Fault::Carrier));
    assert_eq!(host.poll_owned(), Some(Fault::Carrier));
    assert_eq!(host.poll_owned(), Some(Fault::Carrier));
    assert_eq!(host.poll_owned(), Some(Fault::Carrier));
    let (connect, _) =
        wire::decode(state.borrow().sent.last().unwrap()).unwrap();
    reply(&state, connect, Reply::ok(Out::Rds(vec![Rd(1), Rd(2)])));
    assert_eq!(host.poll_owned(), None, "reconnect clears the visible fault");
    assert_eq!(host.poll_owned(), None);
    assert_eq!(state.borrow().sent.last(), Some(&original));
    reply(&state, seq, Reply::ok(Out::Bytes(b"ready".to_vec())));
    assert_eq!(host.poll_owned(), None);
    assert_eq!(
        host.wire().take_completion(id).unwrap().result,
        Ok(Out::Bytes(b"ready".to_vec()))
    );
}
