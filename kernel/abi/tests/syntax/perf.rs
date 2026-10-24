//! Counters are served by the native payload that performed the work.

use std::collections::BTreeMap;

use reovim_kernel_interface::{Error, Handle, Op, Out, Rights};
use reovim_sdk::{decode, encode};
use reovim_syntax_api::{syntax, view};

use super::Rig;

fn read(rig: &Rig, h: Handle, at: u64, len: u32) -> Vec<u8> {
    let Out::Bytes(bytes) = rig.submit(Op::Read { h, at, len }).unwrap() else {
        panic!("counter read");
    };
    bytes
}

fn values(bytes: &[u8]) -> BTreeMap<String, u64> {
    String::from_utf8(bytes.to_vec())
        .unwrap()
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(' ').unwrap();
            (key.to_owned(), value.parse().unwrap())
        })
        .collect()
}

pub fn snapshot(rig: &Rig) -> BTreeMap<String, u64> {
    let rd = rig.resolve("/module/syntax/perf").unwrap();
    let h = rig.open(rd, Rights::READ);
    let result = values(&read(rig, h, 0, 4096));
    rig.close(h);
    result
}

pub fn reset(rig: &Rig) {
    let rd = rig.resolve("/module/syntax/perf").unwrap();
    let handles =
        (0..16).map(|_| rig.open(rd, Rights::READ)).collect::<Vec<_>>();
    assert_eq!(
        rig.submit(Op::Open { rd, rights: Rights::READ }),
        Err(Error::NoSpace)
    );
    let empty = values(&read(rig, handles[0], 0, 4096));
    assert_eq!(empty["fresh_parse.attempts"], 0);
    assert_eq!(empty["incremental_parse.attempts"], 0);
    assert_eq!(empty["query.attempts"], 0);
    for h in handles {
        rig.close(h);
    }
    let h = rig.open(rd, Rights::READ);
    rig.close(h);
}

pub fn journey(rig: &Rig, endpoint: super::Rd, source: super::Rd) {
    let rd = rig.resolve("/module/syntax/perf").unwrap();
    assert_eq!(
        rig.submit(Op::Open { rd, rights: Rights::WRITE }),
        Err(Error::Denied)
    );
    let counter = rig.open(rd, Rights::READ);
    let before = values(&read(rig, counter, 0, 4096));
    let opener = rig.open(endpoint, Rights::WRITE);
    let args = syntax::Open { source, language: "rust".into() };
    let view =
        decode(&rig.call(opener, syntax::hash(), 0, encode(&args)).unwrap())
            .unwrap();
    rig.close(opener);
    let h = rig.open(view, Rights::READ.union(Rights::WRITE));
    super::tokens::tokens(rig, h, 0, 0).unwrap();
    let fresh = values(&read(rig, counter, 0, 4096));
    assert_eq!(
        fresh["fresh_parse.attempts"],
        before["fresh_parse.attempts"] + 1
    );
    assert_eq!(fresh["token.settled"], 1);
    assert_eq!(fresh["token.generation"], 1);
    let snapshot = read(rig, counter, 0, 4096);
    let mut partial = read(rig, counter, 0, 7);
    let range = view::Range { from: 0, to: 0 };
    rig.call(h, view::hash(), 0, encode(&range)).unwrap();
    let invalid = view::Range { from: 1, to: 0 };
    assert_eq!(
        rig.call(h, view::hash(), 0, encode(&invalid)),
        Err(Error::Invalid)
    );
    partial.extend(read(rig, counter, 7, 4096));
    assert_eq!(partial, snapshot, "reads retain the at=0 snapshot");
    let after = values(&read(rig, counter, 0, 4096));
    assert_eq!(after["query.attempts"], fresh["query.attempts"] + 2);
    assert_eq!(after["query.failures"], fresh["query.failures"] + 1);
    assert_eq!(after["query.view"], view.0);
    assert_eq!(after["query.generation"], 1);
    assert_eq!(after["clock_failures"], 0);
    assert!(after["query.max_ns"] >= after["query.last_ns"]);
    assert!(after["query.total_ns"] >= after["query.max_ns"]);
    let edit = view::Edit { base: 1, at: 0, len: 0, text: "fn x() {}".into() };
    rig.call(h, view::hash(), 2, encode(&edit)).unwrap();
    super::tokens::tokens(rig, h, 0, 0).unwrap();
    let parsed = values(&read(rig, counter, 0, 4096));
    assert_eq!(
        parsed["incremental_parse.attempts"],
        after["incremental_parse.attempts"] + 1
    );
    assert_eq!(parsed["incremental_parse.view"], view.0);
    rig.close(h);
    rig.close(counter);
}
