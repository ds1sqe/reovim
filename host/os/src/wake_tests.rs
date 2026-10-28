use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Barrier};

use super::{tty, wake_pair};
use crate::Error;

#[test]
fn notifications_latch_coalesce_and_rearm() {
    let (input, _writer) = UnixStream::pair().unwrap();
    let (sender, receiver) = wake_pair().unwrap();
    let cloned = sender.clone();
    for _ in 0..100 {
        cloned.notify().unwrap();
    }
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Wake
    );
    receiver.received().unwrap();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Idle
    );
    sender.notify().unwrap();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Wake
    );
}

#[test]
fn a_notification_ends_the_wait_without_input() {
    let (input, _writer) = UnixStream::pair().unwrap();
    let (sender, receiver) = wake_pair().unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let notify = barrier.clone();
    let thread = std::thread::spawn(move || {
        notify.wait();
        sender.notify().unwrap();
    });
    barrier.wait();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 2000, Some(&receiver)),
        tty::Ready::Wake
    );
    thread.join().unwrap();
    receiver.received().unwrap();
}

#[test]
fn input_precedes_a_wake_and_preserves_its_notification() {
    let (mut input, mut writer) = UnixStream::pair().unwrap();
    let (sender, receiver) = wake_pair().unwrap();
    sender.notify().unwrap();
    writer.write_all(b"x").unwrap();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Input
    );
    let mut text = [0];
    input.read_exact(&mut text).unwrap();
    assert_eq!(text, *b"x");
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Wake
    );
}

#[test]
fn closing_either_end_is_reported_without_spinning() {
    let (sender, receiver) = wake_pair().unwrap();
    sender.notify().unwrap();
    drop(receiver);
    assert_eq!(sender.notify(), Err(Error::Io));

    let (input, _writer) = UnixStream::pair().unwrap();
    let (sender, receiver) = wake_pair().unwrap();
    drop(sender);
    assert_eq!(
        tty::ready(input.as_raw_fd(), 0, Some(&receiver)),
        tty::Ready::Wake
    );
    assert_eq!(receiver.received(), Err(Error::Io));
}

#[test]
fn a_completion_is_available_before_its_wake() {
    let (input, _writer) = UnixStream::pair().unwrap();
    let (notify, ready) = crate::wake::pair().unwrap();
    let mut job = crate::job::start_woken(0, Some(notify), || "ready").unwrap();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 2000, Some(&ready.0)),
        tty::Ready::Wake,
    );
    assert_eq!(job.poll().unwrap(), Some("ready"));
}

#[test]
fn a_failed_worker_disconnects_before_its_wake() {
    let (input, _writer) = UnixStream::pair().unwrap();
    let (notify, ready) = crate::wake::pair().unwrap();
    let mut job = crate::job::start_woken(0, Some(notify), || {
        panic!("worker failure must wake its observer")
    })
    .unwrap();
    assert_eq!(
        tty::ready(input.as_raw_fd(), 2000, Some(&ready.0)),
        tty::Ready::Wake,
    );
    assert_eq!(job.poll(), Err(Error::Io));
}

#[test]
fn direct_wait_times_out_consumes_the_latch_and_rearms_without_a_terminal() {
    let (sender, mut receiver) = crate::wake::pair().unwrap();
    let began = std::time::Instant::now();
    assert_eq!(receiver.wait(2), Ok(false));
    assert!(began.elapsed() >= std::time::Duration::from_millis(2));
    let cloned = sender.clone();
    for _ in 0..100 {
        cloned.notify().unwrap();
    }
    assert_eq!(receiver.wait(0), Ok(true));
    assert_eq!(receiver.wait(0), Ok(false));
    sender.notify().unwrap();
    drop(cloned);
    drop(sender);
    assert_eq!(receiver.wait(0), Ok(true));
    assert_eq!(receiver.wait(0), Err(Error::Io));
}

#[test]
fn direct_completion_wait_publishes_the_result_before_returning() {
    let (sender, mut receiver) = crate::wake::pair().unwrap();
    let mut job = crate::job::start_woken(0, Some(sender), || "ready").unwrap();
    assert_eq!(receiver.wait(2000), Ok(true));
    assert_eq!(job.poll().unwrap(), Some("ready"));
}

#[test]
fn last_typed_sender_closes_despite_an_incidental_descriptor() {
    let (sender, mut receiver) = wake_pair().unwrap();
    let incidental = sender.writer.stream.try_clone().unwrap();
    let second = sender.clone();
    sender.notify().unwrap();
    drop(second);
    drop(sender);
    let notification = receiver.wait(0);
    let readiness = tty::ready(-1, 0, Some(&receiver));
    let closed = receiver.wait(0);
    drop(incidental);
    let after_close = receiver.wait(0);
    assert_eq!(notification, Ok(true));
    assert_eq!(after_close, Err(Error::Io));
    assert_eq!(
        closed,
        Err(Error::Io),
        "typed-close={closed:?}, retained-fd-ready={readiness:?}, \
         after-fd-close={after_close:?}"
    );
}

#[test]
fn dropping_one_public_sender_clone_keeps_notifications_open() {
    let (sender, mut receiver) = crate::wake::pair().unwrap();
    let remaining = sender.clone();
    drop(sender);
    assert_eq!(receiver.wait(0), Ok(false));
    remaining.notify().unwrap();
    assert_eq!(receiver.wait(0), Ok(true));
    assert_eq!(receiver.wait(0), Ok(false));
    drop(remaining);
    assert_eq!(receiver.wait(0), Err(Error::Io));
}
