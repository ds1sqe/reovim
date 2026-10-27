use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use super::{EVENTS, Reader, received, shutdown, spawn};
use crate::Error;
use crate::term::{Event, Key, Pointer};

fn pipe() -> (Reader, UnixStream) {
    let (input, writer) = UnixStream::pair().unwrap();
    let input: OwnedFd = input.into();
    let reader = spawn(File::from(input), (80, 24)).unwrap();
    (reader, writer)
}

fn ready(reader: &Reader) {
    assert_eq!(
        super::tty::ready(reader.shared.ready.stream.as_raw_fd(), 2000, None),
        super::tty::Ready::Input,
    );
}

fn ended(reader: &Reader) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !reader.thread.is_finished() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(reader.thread.is_finished(), "reader failed to terminate");
}

#[test]
fn stalled_consumer_keeps_decoded_escape_and_later_text_in_order() {
    let (reader, mut writer) = pipe();
    writer.write_all(b"\x1b").unwrap();
    ready(&reader);
    // The producer expired Escape while no consumer read its FIFO.
    writer.write_all(b"x\x1b[106;3u").unwrap();
    let first = reader
        .shared
        .events
        .lock()
        .unwrap()
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let second = reader
        .shared
        .events
        .lock()
        .unwrap()
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    let third = reader
        .shared
        .events
        .lock()
        .unwrap()
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    assert_eq!(first.event, Event::Key(Key::Esc));
    assert_eq!(second.event, Event::Key(Key::Char('x')));
    assert_eq!(third.event, Event::Key(Key::Alt('j')));
    assert!(second.at.duration_since(first.at) >= super::decoder::ESC_WAIT);
    assert!(third.at >= second.at);
    shutdown(reader).unwrap();
}

#[test]
fn full_fifo_latches_failure_before_a_queued_prefix_can_be_consumed() {
    let (reader, mut writer) = pipe();
    writer.write_all(&[b'x'; EVENTS + 1]).unwrap();
    ended(&reader);
    assert!(reader.shared.failed.load(Ordering::Acquire));
    assert_eq!(received(&reader.shared), Err(Error::Io));
    assert!(reader.shared.events.lock().unwrap().try_recv().is_ok());
    assert_eq!(shutdown(reader), Err(Error::Io));
}

#[test]
fn shutdown_wakes_a_reader_with_no_input_and_releases_its_thread() {
    for _ in 0..8 {
        let (reader, _writer) = pipe();
        let before = Instant::now();
        shutdown(reader).unwrap();
        assert!(before.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn eof_and_read_error_are_distinct_from_a_live_empty_fifo() {
    let (reader, writer) = pipe();
    drop(writer);
    ended(&reader);
    assert!(reader.shared.closed.load(Ordering::Acquire));
    assert!(!reader.shared.failed.load(Ordering::Acquire));
    assert_eq!(shutdown(reader), Err(Error::Io));
    let file = OpenOptions::new().write(true).open("/dev/null").unwrap();
    let reader = spawn(file, (80, 24)).unwrap();
    ended(&reader);
    assert!(reader.shared.failed.load(Ordering::Acquire));
    assert_eq!(received(&reader.shared), Err(Error::Io));
    assert_eq!(shutdown(reader), Err(Error::Io));
}

#[test]
fn pointer_packets_and_unicode_use_the_same_real_reader() {
    let (reader, mut writer) = pipe();
    writer.write_all("\x1b[<0;1;2Mé\x1b[13;5u".as_bytes()).unwrap();
    ready(&reader);
    let events: Vec<_> = (0..3)
        .map(|_| {
            reader
                .shared
                .events
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .event
        })
        .collect();
    assert_eq!(
        events,
        [
            Event::Pointer(Pointer {
                row: 1,
                col: 0,
                action: 1,
                button: 1,
                modifiers: 0,
                dy: 0,
                dx: 0,
            }),
            Event::Key(Key::Char('é')),
            Event::Key(Key::CtrlEnter)
        ]
    );
    shutdown(reader).unwrap();
}
