//! Hosted frame admission preserves sequence and replay ownership.

use reovim_kernel_interface::wire::{self, Endpoint, MAX_FRAME_BYTES, Message};
use reovim_kernel_interface::{Error, Handle, Op};

const fn write(bytes: Vec<u8>) -> Message {
    Message::Request(Op::Write { h: Handle(7), at: 0, bytes })
}

#[test]
fn a_refused_frame_does_not_consume_or_retain_a_sequence() {
    let mut endpoint = Endpoint::default();
    let oversized = write(vec![42; MAX_FRAME_BYTES]);
    assert_eq!(endpoint.send_bounded(&oversized), Err(Error::Invalid));
    assert_eq!(endpoint.unanswered(), []);
    let accepted = write(b"kept".to_vec());
    let (seq, bytes) = endpoint.send_bounded(&accepted).unwrap();
    assert_eq!(seq, 0);
    assert_eq!(wire::decode(&bytes), Some((seq, accepted)));
    assert_eq!(endpoint.unanswered(), [(seq, bytes)]);
}

#[test]
fn the_named_frame_bound_includes_the_encoded_request_header() {
    let overhead = wire::encode(0, &write(Vec::new())).len();
    let accepted = write(vec![42; MAX_FRAME_BYTES - overhead]);
    let (_, bytes) = Endpoint::default().send_bounded(&accepted).unwrap();
    assert_eq!(bytes.len(), MAX_FRAME_BYTES);
    assert_eq!(wire::decode(&bytes), Some((0, accepted)));
}

#[test]
fn withdrawing_an_unsent_frame_never_reuses_its_sequence() {
    let mut endpoint = Endpoint::default();
    let (withdrawn, _) = endpoint.send(&write(b"local".to_vec()));
    assert!(endpoint.withdraw_unsent(withdrawn));
    assert!(!endpoint.withdraw_unsent(withdrawn));
    let (next, bytes) = endpoint.send(&write(b"next".to_vec()));
    assert!(next > withdrawn);
    assert_eq!(endpoint.unanswered(), [(next, bytes)]);
}
