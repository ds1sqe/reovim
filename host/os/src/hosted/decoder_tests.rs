use alloc::vec::Vec;
use std::time::{Duration, Instant};

use super::{Decoder, ESC_WAIT, LATE_WAIT, OPEN_WAIT, REST_WAIT};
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
        "\x1b[A\x1bOB\x1b[1;5C\x1b[7~\x1b[8~\x1b[3~\x1b[27u\x1b[97:65;2u",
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
            Key::Delete,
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
        assert_eq!(whole(bytes, at), []);
    }
}

/// The events of `parts`, each with how long after the one before it came.
fn events(parts: &[(&[u8], Duration)], mut at: Instant) -> Vec<Event> {
    let mut decoder = Decoder::new();
    let mut events = Vec::new();
    for (bytes, gap) in parts {
        at += *gap;
        events.extend(read(&mut decoder, bytes, at));
    }
    events.extend(read(&mut decoder, b"", at + REST_WAIT));
    events
}

/// The events of one read.
fn read(decoder: &mut Decoder, bytes: &[u8], at: Instant) -> Vec<Event> {
    let mut events = Vec::new();
    let mut emit = |event, _| {
        events.push(event);
        Ok(())
    };
    decoder.feed(bytes, at, &mut emit).unwrap();
    events
}

fn whole(bytes: &[u8], at: Instant) -> Vec<Event> {
    events(&[(bytes, Duration::ZERO)], at)
}

/// Every kind a terminal sends, and how many events each is.
const KNOWN: [(&[u8], usize); 27] = [
    (b"\x1b[A", 1),
    (b"\x1b[1;5C", 1),
    (b"\x1bOB", 1),
    (b"\x1bOH", 1),
    (b"\x1b[7~", 1),
    (b"\x1b[27;3;120~", 1),
    (b"\x1b[120;5u", 1),
    (b"\x1b[97:65;2u", 1),
    (b"\x1b[120;1:3u", 0),
    (b"\x1b[57352u", 1),
    (b"\x1b[?1u", 0),
    (b"\x1b[<0;12;7M", 1),
    (b"\x1b[<0;12;7m", 1),
    (b"\x1b[<65;12;7M", 1),
    (b"\x1b[I", 0),
    (b"\x1b[O", 0),
    (b"\x1b[200~x\x1b[201~", 1),
    (b"\x1b[201~", 0),
    (b"\x1bOP", 0),
    (b"\x1bO5P", 0),
    (b"\x1b[15;5~", 0),
    (b"\x1b[[A", 0),
    ("é".as_bytes(), 1),
    ("한".as_bytes(), 1),
    ("\u{1f600}".as_bytes(), 1),
    ("\x1bé".as_bytes(), 1),
    ("\x1b한".as_bytes(), 1),
];

/// An Escape by itself is the key, and so is Alt and `O`.
fn alone(half: &[u8], gap: Duration) -> bool {
    match half {
        b"\x1b" => gap >= ESC_WAIT,
        b"\x1bO" => gap >= OPEN_WAIT,
        _ => false,
    }
}

#[test]
fn a_sequence_in_pieces_is_the_sequence_and_never_an_error() {
    let at = Instant::now();
    let gaps = [5, 15, 60, 500, 2000].map(Duration::from_millis);
    for (bytes, count) in KNOWN {
        let mut want = whole(bytes, at);
        assert_eq!(want.len(), count, "{}", bytes.escape_ascii());
        want.push(Event::Key(Key::Char('x')));
        let cuts = (1..bytes.len())
            .flat_map(|cut| gaps.map(|gap| (cut, gap)))
            .filter(|(cut, gap)| !alone(&bytes[..*cut], *gap));
        for (cut, gap) in cuts {
            let (first, rest) = bytes.split_at(cut);
            let parts = [(first, gap), (rest, gap), (&b"x"[..], gap)];
            let text = bytes.escape_ascii();
            assert_eq!(events(&parts, at), want, "{text} {cut} {gap:?}");
        }
    }
}

/// The Escape was given as a key: what one read brings right behind it is
/// still the sequence, and typed keys are still those keys.
#[test]
fn the_rest_of_a_sequence_is_known_behind_an_escape_already_given() {
    let start = Instant::now();
    let before = LATE_WAIT.checked_sub(Duration::from_nanos(1)).unwrap();
    for rest in [
        &b"[A"[..],
        b"[1;5C",
        b"[7~",
        b"[120;5u",
        b"[120;1:3u",
        b"[?1u",
        b"[15;5~",
        b"[<0;12;7M",
        b"[<0;12;7m",
        b"[200~dd\x1b[201~",
        b"[B\x1b[B",
    ] {
        let mut want = alloc::vec![Event::Key(Key::Esc)];
        want.extend(whole(&[b"\x1b", rest].concat(), start));
        for (gap, known) in
            [(ESC_WAIT, true), (before, true), (LATE_WAIT, false)]
        {
            let found = events(&[(b"\x1b", gap), (rest, gap)], start);
            let typed = found.get(1) == Some(&Event::Key(Key::Char('[')));
            let text = rest.escape_ascii();
            assert_eq!((found == want, typed), (known, !known), "{text}");
        }
    }
    for text in ["[", "[p", "[[", "[]", "[h", "[I", "[(", "[<", "OHi", "OA"] {
        let parts = [&b"\x1b"[..], text.as_bytes()];
        let mut want = alloc::vec![Event::Key(Key::Esc)];
        want.extend(text.chars().map(|c| Event::Key(Key::Char(c))));
        assert_eq!(events(&parts.map(|part| (part, ESC_WAIT)), start), want);
    }
    // In reads of their own `[` and `A` are typed.
    let parts = [&b"\x1b"[..], b"[", b"A"].map(|key| (key, ESC_WAIT));
    let want = [Key::Esc, Key::Char('['), Key::Char('A')].map(Event::Key);
    assert_eq!(events(&parts, start), want);
}

#[test]
fn what_is_no_key_is_dropped_alone() {
    let at = Instant::now();
    let long = [&b"\x1b["[..], &[b'1'; 200], b"A"].concat();
    // As long, and a pointer if its middle were left out.
    let far = [&b"\x1b[<0;1"[..], &[b'0'; 80], b";1M"].concat();
    for bytes in [
        &b"\xff"[..],
        b"\xc3",
        b"\xe2\x82",
        b"\x1b[55296u",
        b"\x1b[13;0u",
        b"\x1b[120;1:9u",
        b"\x1b[u",
        b"\x1b[~",
        b"\x1b[99999999999~",
        b"\x1b[!p",
        &long,
        &far,
    ] {
        let mut text = bytes.to_vec();
        text.push(b'x');
        let text = whole(&text, at);
        assert_eq!(text, [Event::Key(Key::Char('x'))], "{bytes:?}");
    }
}

/// A key typed behind the half of a sequence is that key.
#[test]
fn half_a_sequence_ends_where_another_key_begins() {
    let at = Instant::now();
    let up = || Event::Key(Key::Up);
    for half in [&b"\x1b[1;"[..], b"\x1b[<0;1", b"\x1bO5", b"\xe2\x82"] {
        for (next, key) in [
            (&b"\x1b[A"[..], Key::Up),
            (b"\x03", Key::Ctrl('c')),
            (b"\r", Key::Enter),
            ("é".as_bytes(), Key::Char('é')),
        ] {
            let bytes = [half, next, b"\x1b[A"].concat();
            let events = [Event::Key(key), up()];
            assert_eq!(whole(&bytes, at), events, "{bytes:?}");
        }
    }
    let keys = [Key::Esc, Key::Char('x')];
    assert_eq!(whole(b"\x1b\xffx", at), keys.map(Event::Key));
    assert_eq!(whole(b"\x1b\xc3x", at), keys.map(Event::Key));
}

/// Alt and `[` or `O` begin a sequence too: with nothing behind them for
/// long enough they are that key.
#[test]
fn alt_and_a_letter_that_begins_a_sequence_is_a_key_in_the_end() {
    let at = Instant::now();
    for c in ['[', 'O'] {
        let typed = [27, u8::try_from(c).unwrap()];
        let alt = || Event::Key(Key::Alt(c));
        assert_eq!(whole(&typed, at), [alt()]);
        let ctrl = [&typed[..], b"\x03"].concat();
        assert_eq!(whole(&ctrl, at), [alt(), Event::Key(Key::Ctrl('c'))]);
        // A terminal that tells Alt by itself sent an Escape and `c`.
        let told = [&b"\x1b[?1u"[..], &typed].concat();
        let keys = [Key::Esc, Key::Char(c)].map(Event::Key);
        assert_eq!(whole(&told, at), keys);
    }
}

/// Alt and `O` opens a line: what is typed behind it is soon typed text.
#[test]
fn alt_and_o_waits_shorter_for_the_rest_than_alt_and_a_bracket() {
    let at = Instant::now();
    let before = OPEN_WAIT.checked_sub(Duration::from_nanos(1)).unwrap();
    let [alt, new] = [Key::Alt('O'), Key::Char('B')].map(Event::Key);
    for (gap, want) in [
        (before, &[Event::Key(Key::Down)][..]),
        (Duration::from_millis(500), &[alt, new]),
    ] {
        assert_eq!(events(&[(b"\x1bO", gap), (b"B", gap)], at), want);
    }
    let bracket = [(&b"\x1b["[..], ESC_WAIT), (b"B", OPEN_WAIT)];
    assert_eq!(events(&bracket, at), [Event::Key(Key::Down)]);
}

/// The time runs only while nothing waits to be read.
#[test]
fn what_waits_to_be_read_is_not_late() {
    let at = Instant::now();
    let late = at + REST_WAIT;
    for (half, rest, key) in
        [("\x1b", "[B", Key::Down), ("\x1bO", "B", Key::Down)]
    {
        let mut decoder = Decoder::new();
        assert_eq!(read(&mut decoder, half.as_bytes(), at), []);
        decoder.more();
        assert_eq!(decoder.deadline(), None);
        assert_eq!(
            read(&mut decoder, rest.as_bytes(), late),
            [Event::Key(key)]
        );
        // Behind the next read it runs again.
        assert_eq!(read(&mut decoder, b"\x1b", late), []);
        let ended = read(&mut decoder, b"", late + ESC_WAIT);
        assert_eq!(ended, [Event::Key(Key::Esc)]);
    }
}

#[test]
fn random_bytes_are_no_error_and_a_key_behind_them_arrives() {
    const PIECES: &[u8] =
        b"\x1b\x1b\x1b[[O?<>;:0123456789~uMmABx\xc3\xa9\xe2\xff\0\r";
    let mut state = 1_u64;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 32).unwrap()
    };
    let mut decoder = Decoder::new();
    let mut at = Instant::now();
    for _ in 0..20_000 {
        let bytes: Vec<u8> = (0..random() % 100)
            .map(|_| match random() {
                byte if byte % 4 == 0 => byte.to_le_bytes()[1],
                piece => PIECES[piece / 4 % PIECES.len()],
            })
            .collect();
        at += Duration::from_millis([0, 1, 11, 4000][random() % 4]);
        let mut last = Vec::new();
        for (bytes, wait) in [(&bytes[..], 0), (b"\x1b", 0), (b"j", 10)] {
            at += Duration::from_millis(wait);
            last = read(&mut decoder, bytes, at);
        }
        assert_eq!(last, [Key::Esc, Key::Char('j')].map(Event::Key));
    }
}
