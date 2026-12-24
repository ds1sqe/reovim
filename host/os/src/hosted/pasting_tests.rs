use alloc::vec::Vec;
use std::time::{Duration, Instant};

use super::Decoder;
use crate::term::{Event, Key, PASTE, Paste, Refused};

const PAUSE: Duration = Duration::from_millis(500);

/// A terminal whose clock the test moves.
struct Terminal {
    decoder: Decoder,
    now: Instant,
}

impl Terminal {
    fn new() -> Self {
        Self { decoder: Decoder::new(), now: Instant::now() }
    }

    fn sends(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut emit = |event, _| {
            events.push(event);
            Ok(())
        };
        self.decoder.feed(bytes, self.now, &mut emit).unwrap();
        events
    }

    /// What runs out by now.
    fn waits(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        let mut emit = |event, _| {
            events.push(event);
            Ok(())
        };
        self.decoder.expire(self.now, &mut emit).unwrap();
        events
    }

    fn pauses(&mut self) {
        self.now += PAUSE;
    }
}

fn pasted(text: &str) -> Event {
    Event::Paste(Paste::new(text.into()))
}

fn given_up() -> Event {
    Event::Paste(Paste::refused(Refused::GivenUp))
}

#[test]
fn no_byte_of_a_paste_is_a_key_wherever_the_reads_end() {
    let text = "a\x1b[A\x03\x1b\x1b[99;5u\x1b[200~\x1b[201\0é";
    let sent = alloc::format!("i\x1b[200~{text}\x1b[201~j");
    let sent = sent.as_bytes();
    for cut in 1..sent.len() {
        let mut terminal = Terminal::new();
        let mut events = terminal.sends(&sent[..cut]);
        events.extend(terminal.sends(&sent[cut..]));
        let i = Event::Key(Key::Char('i'));
        let j = Event::Key(Key::Char('j'));
        assert_eq!(events, [i, pasted(text), j], "cut at {cut}");
    }
}

#[test]
fn every_line_end_of_a_paste_is_a_newline() {
    let events = Terminal::new().sends(b"\x1b[200~a\r\nb\rc\nd\r\x1b[201~");
    assert_eq!(events, [pasted("a\nb\nc\nd\n")]);
}

#[test]
fn a_paste_past_the_most_is_refused_whole_and_keeps_nothing() {
    let mut terminal = Terminal::new();
    assert_eq!(terminal.sends(b"\x1b[200~"), []);
    let part = alloc::vec![b'x'; 1 << 20];
    for _ in 0..=PASTE >> 20 {
        assert_eq!(terminal.sends(&part), []);
    }
    let kept = terminal.decoder.pasting.as_ref().unwrap().bytes.capacity();
    assert!(kept < 1 << 10, "{kept} bytes of it are kept");
    let events = terminal.sends(b"yy\x1b[201~j");
    let [Event::Paste(paste), Event::Key(Key::Char('j'))] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(paste.text(), Err(Refused::Long));
}

/// Ctrl-C in the bytes of a paste is text, and by itself after a pause a
/// person's, who has no other way out when the end never comes.
#[test]
fn ctrl_c_gives_up_a_paste_that_does_not_end() {
    for ctrl_c in [&b"\x03"[..], b"\x1b[99;5u"] {
        let mut terminal = Terminal::new();
        assert_eq!(terminal.sends(b"\x1b[200~text"), []);
        assert_eq!(terminal.sends(ctrl_c), [], "in the flow of the text");
        terminal.pauses();
        assert_eq!(terminal.sends(b"j"), []);
        terminal.pauses();
        assert_eq!(terminal.sends(ctrl_c), [given_up()]);
        assert_eq!(terminal.sends(b"more"), [], "the rest is no key");
        terminal.pauses();
        assert_eq!(terminal.sends(b"more of a slow paste"), []);
        terminal.pauses();
        assert_eq!(terminal.sends(b"j"), [Event::Key(Key::Char('j'))]);
    }
}

#[test]
fn the_end_of_a_paste_given_up_gives_the_keys_back() {
    let mut terminal = Terminal::new();
    assert_eq!(terminal.sends(b"\x1b[200~text"), []);
    terminal.pauses();
    assert_eq!(terminal.sends(b"\x03"), [given_up()]);
    assert_eq!(terminal.sends(b"rest\x1b[20"), []);
    let j = Event::Key(Key::Char('j'));
    assert_eq!(terminal.sends(b"1~j"), [j]);
}

/// Pressed again after the pause it is a key as any other.
#[test]
fn a_second_ctrl_c_is_a_key() {
    let mut terminal = Terminal::new();
    assert_eq!(terminal.sends(b"\x1b[200~text"), []);
    terminal.pauses();
    assert_eq!(terminal.sends(b"\x03"), [given_up()]);
    terminal.pauses();
    let events = terminal.sends(b"\x03");
    assert_eq!(events, [Event::Key(Key::Ctrl('c'))]);
}

/// An end without a begin, as after a paste given up, is no key.
#[test]
fn an_end_mark_alone_is_nothing() {
    assert_eq!(Terminal::new().sends(b"\x1b[201~"), []);
}

/// The Escape that begins the end mark can be cut off from it for longer
/// than an Escape typed alone waits, and `ESC O` longer than Alt and `O`.
#[test]
fn an_escape_cut_off_inside_a_paste_is_no_key() {
    for millis in [15, 150, 600, 4000] {
        for (first, rest, text) in [
            (&b"ab\x1b"[..], &b"[201~x"[..], "ab"),
            (b"ab\x1b[", b"201~x", "ab"),
            (b"ab\x1bO", b"B\x1b[201~x", "ab\x1bOB"),
            (b"ab\x1b", b"[B\x1b[201~x", "ab\x1b[B"),
        ] {
            let mut terminal = Terminal::new();
            let mut events = terminal.sends(b"\x1b[200~");
            events.extend(terminal.sends(first));
            assert_eq!(terminal.decoder.deadline(), None);
            terminal.now += Duration::from_millis(millis);
            events.extend(terminal.waits());
            events.extend(terminal.sends(rest));
            let x = Event::Key(Key::Char('x'));
            assert_eq!(events, [pasted(text), x], "{first:?} {millis} ms");
        }
    }
}

/// The mark right behind an Escape already given opens the paste.
#[test]
fn a_mark_late_behind_its_escape_opens_the_paste() {
    let mut terminal = Terminal::new();
    let mut events = terminal.sends(b"\x1b");
    terminal.now += Duration::from_millis(20);
    events.extend(terminal.waits());
    events.extend(terminal.sends(b"[200~dd\x1b[201~j"));
    let [esc, j] = [Key::Esc, Key::Char('j')].map(Event::Key);
    assert_eq!(events, [esc, pasted("dd"), j]);
}
