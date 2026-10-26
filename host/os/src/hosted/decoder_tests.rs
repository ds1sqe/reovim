use alloc::vec::Vec;
use std::time::{Duration, Instant};

use super::{Decoder, ESC_WAIT};
use crate::Error;
use crate::term::{Event, Key, Pointer};

fn feed(
    decoder: &mut Decoder,
    bytes: &[u8],
    at: Instant,
    keys: &mut Vec<(Key, Instant)>,
) -> Result<(), Error> {
    decoder.feed(bytes, at, &mut |event, at| {
        let Event::Key(key) = event else { panic!("unexpected pointer") };
        keys.push((key, at));
        Ok(())
    })
}

#[test]
fn escape_deadline_is_independent_of_the_consumer() {
    let before = ESC_WAIT.checked_sub(Duration::from_nanos(1)).unwrap();
    for gap in [before, ESC_WAIT] {
        let mut decoder = Decoder::new();
        let mut keys = Vec::new();
        let at = Instant::now();
        feed(&mut decoder, b"\x1b", at, &mut keys).unwrap();
        assert_eq!(keys, [] as [(Key, Instant); 0]);
        feed(&mut decoder, b"j", at + gap, &mut keys).unwrap();
        let expected = if gap < ESC_WAIT {
            alloc::vec![(Key::Alt('j'), at)]
        } else {
            alloc::vec![(Key::Esc, at), (Key::Char('j'), at + gap)]
        };
        assert_eq!(keys, expected);
    }
}

#[test]
fn lone_escape_expires_at_its_observed_deadline() {
    let mut decoder = Decoder::new();
    let mut keys = Vec::new();
    let at = Instant::now();
    feed(&mut decoder, b"\x1b", at, &mut keys).unwrap();
    let mut emit = |event, at| {
        let Event::Key(key) = event else { panic!("unexpected pointer") };
        keys.push((key, at));
        Ok(())
    };
    decoder.expire(at + ESC_WAIT, &mut emit).unwrap();
    assert_eq!(keys, [(Key::Esc, at)]);
    assert_eq!(decoder.deadline(), None);
}

#[test]
fn observed_explicit_alt_or_kitty_flags_disambiguate_later_raw_bursts() {
    for evidence in
        [&b"\x1b[?1u"[..], b"\x1b[120;3u", b"\x1b[27;3;120~", b"\x1b[120;3:3u"]
    {
        let mut decoder = Decoder::new();
        let mut keys = Vec::new();
        let at = Instant::now();
        feed(&mut decoder, evidence, at, &mut keys).unwrap();
        keys.clear();
        feed(&mut decoder, b"\x1bx\x1b[120;3u", at, &mut keys).unwrap();
        assert_eq!(
            keys,
            [(Key::Esc, at), (Key::Char('x'), at), (Key::Alt('x'), at)]
        );
    }
}

#[test]
fn no_capability_reply_does_not_invent_explicit_alt_support() {
    let mut decoder = Decoder::new();
    let mut keys = Vec::new();
    let at = Instant::now();
    feed(&mut decoder, b"\x1b[?0u\x1bx", at, &mut keys).unwrap();
    assert_eq!(keys, [(Key::Alt('x'), at)]);
}

#[test]
fn controls_and_unicode_keep_their_order_across_read_boundaries() {
    let mut decoder = Decoder::new();
    let mut keys = Vec::new();
    let at = Instant::now();
    for byte in "\x1b\x0fxé한\t\r".as_bytes() {
        feed(&mut decoder, &[*byte], at, &mut keys).unwrap();
    }
    let actual: Vec<_> = keys.iter().map(|(key, _)| *key).collect();
    assert_eq!(
        actual,
        [
            Key::Esc,
            Key::Ctrl('o'),
            Key::Char('x'),
            Key::Char('é'),
            Key::Char('한'),
            Key::Tab,
            Key::Enter
        ]
    );
}

#[test]
fn encoded_keys_navigation_repeats_and_releases_use_existing_meanings() {
    let mut decoder = Decoder::new();
    let mut keys = Vec::new();
    let at = Instant::now();
    let bytes = concat!(
        "\x1b[13;2u\x1b[13;5u\x1b[120;1:2u\x1b[120;1:3u",
        "\x1b[A\x1bOB\x1b[1;5C\x1b[7~\x1b[8~\x1b[27u\x1b[97:65;2u",
    );
    for byte in bytes.as_bytes() {
        feed(&mut decoder, &[*byte], at, &mut keys).unwrap();
    }
    let actual: Vec<_> = keys.iter().map(|(key, _)| *key).collect();
    assert_eq!(
        actual,
        [
            Key::ShiftEnter,
            Key::CtrlEnter,
            Key::Char('x'),
            Key::Up,
            Key::Down,
            Key::Right,
            Key::Home,
            Key::End,
            Key::Esc,
            Key::Char('A')
        ]
    );
}

#[test]
fn unsupported_complete_packets_never_inject_their_payload_as_keys() {
    let mut decoder = Decoder::new();
    let mut keys = Vec::new();
    let at = Instant::now();
    feed(
        &mut decoder,
        b"\x1b[999~\x1b[I\x1b[<128;1;2M\x1b[12;30R\x1bOPx",
        at,
        &mut keys,
    )
    .unwrap();
    assert_eq!(keys, [(Key::Char('x'), at)]);
}

#[test]
fn mouse_packets_keep_keys_buttons_modifiers_and_wheels_in_order() {
    let mut decoder = Decoder::new();
    let at = Instant::now();
    let mut events = Vec::new();
    let bytes =
        b"x\x1b[<28;5;3M\x1b[<32;7;4M\x1b[<64;7;4M\x1b[<67;7;4M\x1b[<0;7;4m";
    for byte in bytes {
        decoder
            .feed(&[*byte], at, &mut |event, when| {
                events.push((event, when));
                Ok(())
            })
            .unwrap();
    }
    let press = Pointer {
        row: 2,
        col: 4,
        action: 1,
        button: 1,
        modifiers: 7,
        dy: 0,
        dx: 0,
    };
    let drag = Pointer { row: 3, col: 6, action: 0, modifiers: 0, ..press };
    assert_eq!(
        events,
        [
            (Event::Key(Key::Char('x')), at),
            (Event::Pointer(press), at),
            (Event::Pointer(drag), at),
            (
                Event::Pointer(Pointer {
                    action: 3,
                    button: 0,
                    dy: -1,
                    ..drag
                }),
                at
            ),
            (
                Event::Pointer(Pointer { action: 3, button: 0, dx: 1, ..drag }),
                at
            ),
            (Event::Pointer(Pointer { action: 2, ..drag }), at),
        ]
    );
}

#[test]
fn malformed_mouse_coordinates_do_not_become_pointer_events() {
    let at = Instant::now();
    for bytes in [
        &b"\x1b[<0;0;1M"[..],
        b"\x1b[<0;1;0M",
        b"\x1b[<0;1M",
        b"\x1b[<0;1;2;3M",
        b"\x1b[<0;65537;1M",
    ] {
        assert_eq!(
            feed(&mut Decoder::new(), bytes, at, &mut Vec::new()),
            Err(Error::Io),
        );
    }
}

#[test]
fn malformed_oversized_or_timed_out_sequences_fail_explicitly() {
    let at = Instant::now();
    for bytes in [&b"\xff"[..], b"\x1b[55296u", b"\x1b[13;0u"] {
        assert_eq!(
            feed(&mut Decoder::new(), bytes, at, &mut Vec::new()),
            Err(Error::Io)
        );
    }
    let mut decoder = Decoder::new();
    feed(&mut decoder, b"\x1b[", at, &mut Vec::new()).unwrap();
    assert_eq!(
        feed(&mut decoder, b"x", at + ESC_WAIT, &mut Vec::new()),
        Err(Error::Io)
    );
    let mut oversized = alloc::vec![27, b'['];
    oversized.extend_from_slice(&[b'1'; 63]);
    assert_eq!(
        feed(&mut Decoder::new(), &oversized, at, &mut Vec::new()),
        Err(Error::Io)
    );
}
