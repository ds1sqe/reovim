use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use super::{EVENTS, READ, Reader, received, shutdown, spawn};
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

fn letters(count: usize) -> Vec<u8> {
    (0..count).map(|at| b'a' + u8::try_from(at % 26).unwrap()).collect()
}

fn full_fifo() -> (Reader, Vec<u8>, std::io::PipeWriter) {
    let bytes = letters(EVENTS + 512);
    let (reader, writer) = full_fifo_of(&bytes);
    (reader, bytes, writer)
}

fn full_fifo_of(bytes: &[u8]) -> (Reader, std::io::PipeWriter) {
    // Some kernels count consumed bytes in Unix socket FIONREAD.
    let (input, mut writer) = std::io::pipe().unwrap();
    let fd: OwnedFd = input.try_clone().unwrap().into();
    let reader = spawn(File::from(fd), (80, 24)).unwrap();
    writer.write_all(bytes).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let pending =
            usize::try_from(rustix::io::ioctl_fionread(&input).unwrap())
                .unwrap();
        if bytes.len() - pending > EVENTS {
            assert!(pending > 0, "reader stops before draining the burst");
            assert!(!reader.thread.is_finished());
            return (reader, writer);
        }
        assert!(Instant::now() < deadline, "reader never reached full FIFO");
        std::thread::yield_now();
    }
}

#[test]
fn full_fifo_retains_burst_order_until_consumer_credit() {
    let (reader, input, _writer) = full_fifo();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut actual = Vec::new();
    while actual.len() < input.len() && Instant::now() < deadline {
        if let Some(event) = received(&reader.shared).unwrap() {
            actual.push(event);
        }
    }
    let expected: Vec<_> = input
        .into_iter()
        .map(|byte| Event::Key(Key::Char(char::from(byte))))
        .collect();
    assert_eq!(actual, expected);
    assert!(!reader.shared.failed.load(Ordering::Acquire));
    shutdown(reader).unwrap();
}

/// A read ends on an Escape, and the app takes no event for longer than an
/// Escape alone waits: the rest is there all the while.
#[test]
fn an_escape_is_not_alone_while_the_rest_waits_to_be_read() {
    let mut bytes = letters(EVENTS + READ - 1);
    let count = bytes.len();
    bytes.extend_from_slice(b"\x1b[B");
    let (reader, _writer) = full_fifo_of(&bytes);
    let full = Instant::now();
    while full.elapsed() <= super::decoder::ESC_WAIT * 2 {
        std::thread::yield_now();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut last = None;
    let mut taken = 0;
    while taken <= count && Instant::now() < deadline {
        if let Some(event) = received(&reader.shared).unwrap() {
            taken += 1;
            last = Some(event);
        }
    }
    assert_eq!((taken, last), (count + 1, Some(Event::Key(Key::Down))));
    shutdown(reader).unwrap();
}

#[test]
fn shutdown_interrupts_full_fifo_without_failure() {
    let (reader, _input, _writer) = full_fifo();
    let before = Instant::now();
    shutdown(reader).unwrap();
    assert!(before.elapsed() < Duration::from_secs(2));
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

/// Input can wake the reader between the flag and the wake-up, which then
/// finds nobody.
#[test]
fn a_reader_that_ends_before_its_wake_up_shuts_down_cleanly() {
    for waiting in ["x", "\x1b", "\x1b[1;", &"x".repeat(EVENTS * 2)] {
        let (reader, mut writer) = pipe();
        reader.stop.store(true, Ordering::Release);
        writer.write_all(waiting.as_bytes()).unwrap();
        ended(&reader);
        shutdown(reader).unwrap();
    }
}

#[test]
fn shutdown_ends_a_reader_that_holds_half_a_sequence() {
    for half in [&b"\x1b"[..], b"\x1b[", b"\x1b[1;", b"\x1b[<0;1", b"\xc3"] {
        // Some kernels count consumed bytes in Unix socket FIONREAD.
        let (input, mut writer) = std::io::pipe().unwrap();
        let fd: OwnedFd = input.try_clone().unwrap().into();
        let reader = spawn(File::from(fd), (80, 24)).unwrap();
        writer.write_all(half).unwrap();
        while rustix::io::ioctl_fionread(&input).unwrap() > 0 {
            std::thread::yield_now();
        }
        shutdown(reader).unwrap();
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

#[test]
fn vmin_zero_empty_read_keeps_the_live_reader() {
    const CHILD: &str = "REOVIM_INPUT_EMPTY_READ";
    if let Ok(marker) = std::env::var(CHILD) {
        crossterm::terminal::enable_raw_mode().unwrap();
        let mut file = super::input_file().unwrap();
        super::super::configure_input(&file).unwrap();
        assert_eq!(rustix::io::ioctl_fionread(&file).unwrap(), 0);
        let mut decoder = super::decoder::Decoder::new();
        let mut bytes = [0; super::READ];
        let open = super::read_bytes(
            &mut file,
            &mut bytes,
            &mut decoder,
            &mut |_, _| panic!("empty source emitted an event"),
        )
        .unwrap();
        crossterm::terminal::disable_raw_mode().unwrap();
        std::fs::write(marker, if open { "live" } else { "eof" }).unwrap();
        return;
    }
    let name = format!("reovim-empty-read-{}", std::process::id());
    let marker = std::env::temp_dir().join(format!("{name}.done"));
    let command = format!(
        concat!(
            "'{}' --exact ",
            "backend::input::tests::",
            "vmin_zero_empty_read_keeps_the_live_reader ",
            "--nocapture"
        ),
        std::env::current_exe().unwrap().display()
    );
    assert!(
        std::process::Command::new("tmux")
            .args(["-L", &name, "-f", "/dev/null", "new-session", "-d", "-e"])
            .arg(format!("{CHILD}={}", marker.display()))
            .arg(command)
            .env_remove("NO_COLOR")
            .env("SHELL", "/bin/bash")
            .status()
            .unwrap()
            .success()
    );
    let end = Instant::now() + Duration::from_secs(5);
    while !marker.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = std::process::Command::new("tmux")
        .args(["-L", &name, "kill-server"])
        .stderr(std::process::Stdio::null())
        .status();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "live");
    std::fs::remove_file(marker).unwrap();
}

/// Whether a Ctrl-C ends a wait is kept for the whole process, so the
/// test has one of its own.
#[test]
fn a_ctrl_c_on_a_cooked_terminal_ends_a_wait() {
    use super::super::{catch_interrupt, stopped, unanswered};
    const CHILD: &str = "REOVIM_COOKED_INTERRUPT";
    if std::env::var_os(CHILD).is_none() {
        let test = std::thread::current();
        let child =
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test.name().unwrap()])
                .env(CHILD, "1")
                .output()
                .unwrap();
        let told = String::from_utf8_lossy(&child.stdout);
        assert!(told.contains("1 passed"), "{told}");
        return;
    }
    catch_interrupt();
    assert_eq!(unanswered(WORDS), Ok(false));
    assert!(!stopped());
    let pid = alloc::format!("{}", std::process::id());
    let sent = std::process::Command::new("kill").args(["-INT", &pid]).status();
    assert!(sent.unwrap().success());
    let end = Instant::now() + Duration::from_secs(5);
    while unanswered(WORDS) == Ok(false) {
        assert!(Instant::now() < end, "the wait goes on");
        std::thread::yield_now();
    }
    assert!(stopped(), "the editor leaves");
}

const WORDS: &str = "nobody answers";
const SHOWN: &[u8] = b"\x1b7\x1b[24;1H\x1b[2K\x1b[7mnobody answers\x1b[0m\x1b8";

/// One look of a wait, and what it wrote.
fn look(reader: &Reader) -> (bool, Vec<u8>) {
    let mut out = Vec::new();
    let leave = super::waited(&reader.shared, WORDS, (80, 24), &mut out);
    (leave.unwrap(), out)
}

/// `keys` are typed while the words stand; whether they end the wait.
fn typed(reader: &Reader, writer: &mut impl Write, keys: &[u8]) -> bool {
    let count = |reader: &Reader| {
        let unread = reader.shared.unread.lock().unwrap();
        unread.kept.len()
    };
    let all = count(reader) + keys.len();
    writer.write_all(keys).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        let (leave, out) = look(reader);
        assert_eq!(out, b"", "the words are written once");
        if leave || count(reader) == all {
            return leave;
        }
        std::thread::yield_now();
    }
    panic!("a key never came");
}

fn kept(reader: &Reader) -> Vec<Event> {
    core::iter::from_fn(|| received(&reader.shared).unwrap()).collect()
}

fn events(keys: &str) -> Vec<Event> {
    let key = |c| match c {
        '\x03' => Key::Ctrl('c'),
        c => Key::Char(c),
    };
    keys.chars().map(|c| Event::Key(key(c))).collect()
}

#[test]
fn two_ctrl_c_in_a_row_under_the_words_end_a_wait() {
    let (reader, mut writer) = pipe();
    // Typed before the words stood there, so it answers nothing.
    writer.write_all(b"\x03").unwrap();
    ready(&reader);
    assert_eq!(look(&reader), (false, SHOWN.to_vec()));
    assert_eq!(look(&reader), (false, Vec::new()));
    assert!(!typed(&reader, &mut writer, b"\x03b\x03"));
    assert!(typed(&reader, &mut writer, b"\x03"));
    shutdown(reader).unwrap();
}

#[test]
fn a_wait_that_ends_by_itself_gives_every_key_back_in_order() {
    let (reader, mut writer) = pipe();
    assert_eq!(look(&reader), (false, SHOWN.to_vec()));
    let burst: String = "keys".chars().cycle().take(EVENTS + 512).collect();
    assert!(!typed(&reader, &mut writer, burst.as_bytes()));
    assert!(!typed(&reader, &mut writer, b"\x03"));
    assert_eq!(*reader.shared.size.lock().unwrap(), (80, 24));
    super::resumed(&reader.shared).unwrap();
    // No size of a terminal: the next look at it is a resize, a frame.
    assert_eq!(*reader.shared.size.lock().unwrap(), (0, 0));
    writer.write_all(b"z").unwrap();
    ready(&reader);
    let mut back = kept(&reader);
    let end = Instant::now() + Duration::from_secs(5);
    while back.last() != events("z").last() && Instant::now() < end {
        back.extend(kept(&reader));
    }
    assert_eq!(back, events(&(burst + "\x03z")));
    // The next wait writes its words again and counts from none.
    assert_eq!(look(&reader), (false, SHOWN.to_vec()));
    assert!(!typed(&reader, &mut writer, b"\x03"));
    shutdown(reader).unwrap();
}

#[test]
fn a_narrow_terminal_cuts_the_words() {
    let (reader, _writer) = pipe();
    let mut out = Vec::new();
    super::waited(&reader.shared, WORDS, (6, 9), &mut out).unwrap();
    assert_eq!(out, b"\x1b7\x1b[9;1H\x1b[2K\x1b[7mnobody\x1b[0m\x1b8");
    shutdown(reader).unwrap();
}

/// A full queue holds the reader, and the Ctrl-C is behind it.
#[test]
fn a_wait_takes_more_keys_than_the_queue_holds() {
    let (reader, input, mut writer) = full_fifo();
    assert_eq!(look(&reader), (false, SHOWN.to_vec()));
    assert!(typed(&reader, &mut writer, b"\x03\x03"));
    let all = input.len() + 2;
    assert_eq!(reader.shared.unread.lock().unwrap().kept.len(), all);
    shutdown(reader).unwrap();
}
