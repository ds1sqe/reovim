//! Pointer observation is independent from keyboard focus and other readers.

use super::{Calls, Dev, Error, Handle, NONE, Rig, Rights, clock, decode};
use super::{encode, none, ops};
use reovim_client_api::windows::{pointer, scrolling};

const fn event() -> pointer::Event {
    pointer::Event {
        seq: 999,
        when: 999,
        source: NONE,
        window: NONE,
        mapping: 0,
        row: -2,
        col: 3,
        action: 0,
        button: 0,
        modifiers: 0,
        dy: 0,
        dx: 0,
        host_momentum: false,
    }
}

fn take(ctx: &dyn Calls, h: Handle) -> Option<pointer::Event> {
    let bytes = ops::read(ctx, h, 0, 4096).unwrap();
    (!bytes.is_empty()).then(|| decode(&bytes).unwrap())
}

#[test]
fn whole_pointer_events_are_stamped_and_read_independently() {
    let rig = Rig::new("dev-pointer-readers");
    let it = Dev::boot(&rig, none(), "", None, None);
    let ctx = it.calls();
    let rd = it.at("input/pointer");
    let first = ctx.open(rd, Rights::READ).unwrap();
    let second = ctx.open(rd, Rights::READ).unwrap();
    let before = clock::now();
    it.put(rd, encode(&event()));
    assert_eq!(ops::read(&ctx, first, 0, 1), Err(Error::Invalid));
    let got = take(&ctx, first).unwrap();
    assert_eq!(got.seq, 1);
    assert_eq!(got.source, it.host.wire().cid());
    assert!(got.when >= before);
    assert_eq!((got.row, got.col), (-2, 3));
    assert_eq!(take(&ctx, second), Some(got));
    assert_eq!(take(&ctx, first), None);
    let third = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(take(&ctx, third), None);
    ops::shut(&ctx, &[first, second, third]);
}

#[test]
fn invalid_pointer_packets_preserve_the_next_sequence() {
    let rig = Rig::new("dev-pointer-validation");
    let it = Dev::boot(&rig, none(), "", None, None);
    let ctx = it.calls();
    let rd = it.at("input/pointer");
    let h = ctx.open(rd, Rights::READ).unwrap();
    let bad = [
        pointer::Event { action: 5, ..event() },
        pointer::Event { button: 4, ..event() },
        pointer::Event { modifiers: 8, ..event() },
        pointer::Event { action: 1, ..event() },
        pointer::Event { action: 3, button: 1, ..event() },
        pointer::Event { dy: 1, ..event() },
        pointer::Event { dx: 1, ..event() },
        pointer::Event { host_momentum: true, ..event() },
    ];
    for value in bad {
        assert_eq!(ops::put(&ctx, rd, encode(&value)), Err(Error::Invalid));
        assert_eq!(take(&ctx, h), None);
    }
    it.put(rd, encode(&pointer::Event { action: 3, dy: 2, ..event() }));
    let got = take(&ctx, h).unwrap();
    assert_eq!((got.seq, got.dy), (1, 2));
    let seek = pointer::Event {
        action: 4,
        window: it.at("windows/0"),
        row: 17,
        col: 0,
        ..event()
    };
    for invalid in [
        pointer::Event { window: NONE, ..seek },
        pointer::Event { row: -1, ..seek },
        pointer::Event { col: 1, ..seek },
        pointer::Event { button: 1, ..seek },
        pointer::Event { dy: 1, ..seek },
        pointer::Event { host_momentum: true, ..seek },
    ] {
        assert_eq!(ops::put(&ctx, rd, encode(&invalid)), Err(Error::Invalid));
        assert_eq!(take(&ctx, h), None);
    }
    it.put(rd, encode(&seek));
    let got = take(&ctx, h).unwrap();
    assert_eq!((got.seq, got.action, got.row), (2, 4, 17));
    ops::close(&ctx, h).unwrap();
}

#[test]
fn pointer_retention_reports_a_gap_without_affecting_the_keyboard() {
    let rig = Rig::new("dev-pointer-gap");
    let it = Dev::boot(&rig, none(), "", None, None);
    let ctx = it.calls();
    let rd = it.at("input/pointer");
    let h = ctx.open(rd, Rights::READ).unwrap();
    let key = ctx.open(it.at("input/keyboard"), Rights::READ).unwrap();
    for _ in 0..1025 {
        it.put(rd, encode(&event()));
    }
    assert_eq!(take(&ctx, h).unwrap().seq, 2);
    assert_eq!(super::took(&ctx, key).unwrap(), None);
    ops::shut(&ctx, &[h, key]);
}

#[test]
fn kinetic_is_explicitly_disabled_until_configured() {
    let rig = Rig::new("dev-kinetic-setting");
    let it = Dev::boot(&rig, none(), "", None, None);
    let ctx = it.calls();
    let h = ctx
        .open(it.at("scrolling"), Rights::READ.union(Rights::WRITE))
        .unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut call = scrolling::Call(&mut calls, h);
    assert!(!call.kinetic().unwrap());
    call.configure(true).unwrap();
    assert!(call.kinetic().unwrap());
    call.configure(false).unwrap();
    assert!(!call.kinetic().unwrap());
    ops::close(&ctx, h).unwrap();
}
