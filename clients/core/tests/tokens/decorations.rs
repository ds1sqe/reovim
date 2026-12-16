//! Two visible parts of one draft using one syntax view.

use super::{Draft, scripted_draft};
use reovim_kernel_interface::{Calls, Error, Reply, Rights};
use reovim_sdk::{decode, encode, ops};
use reovim_syntax_api::view;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn decorations(
    draft: &Draft,
    from: u64,
    to: u64,
) -> Result<view::Decorations, Error> {
    let own = draft.host.own();
    let rd = ops::lookup(&own, draft.rd, "syntax").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let mut ctx: &dyn Calls = &own;
    let answer = view::Call(&mut ctx, h).decorations(view::Range { from, to });
    ops::close(&own, h).unwrap();
    answer
}

fn marks(at: u64, generation: u64, settled: bool) -> Reply<Vec<u8>> {
    Reply::ok(encode(&view::Decorations {
        generation,
        settled,
        items: vec![view::Decoration { at, len: 1, kind: "mark".into() }],
    }))
}

fn finished(draft: &Draft, start: u64, revision: u64) -> bool {
    let result = decorations(draft, start, start + 10);
    if result == Err(Error::Busy) {
        return false;
    }
    let answer = result.unwrap();
    assert!(answer.settled);
    assert_eq!(answer.generation, revision);
    assert_eq!(answer.items[0].at, start);
    true
}

#[test]
fn alternating_cold_ranges_after_an_edit_both_finish() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let calls = seen.clone();
    let generation = Rc::new(Cell::new(1));
    let current = generation.clone();
    let (_rig, draft) =
        scripted_draft("two-ranges", 7, &vec![b'a'; 64_000], move |bytes| {
            let range: view::Range = decode(bytes).unwrap();
            let mut calls = calls.borrow_mut();
            calls.push((range.from, range.to, current.get()));
            // Like the native query, a different range cancels this walk.
            if calls
                .iter()
                .rev()
                .take_while(|c| **c == calls[calls.len() - 1])
                .count()
                < 3
            {
                return Reply::err(Error::Busy);
            }
            marks(range.from, current.get(), true)
        });
    for revision in [1, 2] {
        generation.set(revision);
        if revision == 2 {
            draft.edit(0, 1, "b");
        }
        let mut ready = [false; 2];
        for _ in 0..8 {
            ready[0] |= finished(&draft, 0, revision);
            ready[1] |= finished(&draft, 63_990, revision);
        }
        assert_eq!(ready, [true, true]);
        let calls = seen.borrow();
        let asked: Vec<_> = calls.iter().filter(|c| c.2 == revision).collect();
        assert_eq!(asked.len(), 6, "only unfinished ranges need another call");
        assert!(asked.iter().all(|c| c.1 == c.0 + 10));
    }
}

#[test]
fn a_later_window_finishes_work_if_the_first_window_closes() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let calls = seen.clone();
    let (_rig, draft) = scripted_draft("other-range", 7, b"ab", move |bytes| {
        let range: view::Range = decode(bytes).unwrap();
        let mut calls = calls.borrow_mut();
        calls.push(range.from);
        if calls.len() < 3 {
            return Reply::err(Error::Busy);
        }
        marks(range.from, 1, true)
    });
    assert_eq!(decorations(&draft, 0, 1), Err(Error::Busy));
    let answer = (0..5)
        .find_map(|_| decorations(&draft, 1, 2).ok())
        .expect("switching windows cannot strand an unfinished query");
    assert_eq!(answer.items[0].at, 1);
    assert_eq!(*seen.borrow(), [0, 0, 0, 1]);
}

#[test]
fn exact_hits_expire_at_the_bound_and_never_cover_a_failed_subrange() {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let (_rig, draft) =
        scripted_draft("bounded-marks", 7, &[b'x'; 80], move |bytes| {
            count.set(count.get() + 1);
            let range: view::Range = decode(bytes).unwrap();
            if range.to == 1 {
                return Reply::err(Error::Unsupported);
            }
            marks(range.from, 1, true)
        });
    for start in 0..8 {
        assert!(decorations(&draft, start, start + 2).unwrap().settled);
    }
    assert_eq!(decorations(&draft, 0, 2).unwrap().items[0].at, 0);
    assert_eq!(calls.get(), 8);
    assert_eq!(decorations(&draft, 0, 1), Err(Error::Unsupported));
    assert_eq!(decorations(&draft, 10, 12).unwrap().items[0].at, 10);
    assert_eq!(decorations(&draft, 0, 2).unwrap().items[0].at, 0);
    assert_eq!(calls.get(), 11, "the ninth settled range evicts the first");
}

#[test]
fn unfinished_and_invalid_answers_never_enter_the_settled_cache() {
    let calls = Cell::new(0);
    let (_rig, draft) =
        scripted_draft("provisional-marks", 7, b"abcd", move |_| {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => marks(0, 1, false),
                2 => marks(4, 1, true),
                3 => Reply::err(Error::NoSpace),
                4 => marks(1, 1, true),
                _ => Reply::err(Error::Invalid),
            }
        });
    let read = || decorations(&draft, 0, 2);
    let initial = read().unwrap();
    assert!(!initial.settled);
    assert_eq!(initial.items[0].at, 0);
    assert_eq!(read(), Err(Error::Invalid));
    assert_eq!(read(), Err(Error::NoSpace));
    let complete = read().unwrap();
    assert!(complete.settled);
    assert_eq!(complete.items[0].at, 1);
    assert_eq!(read(), Ok(complete));
}

#[test]
fn a_competing_request_returns_failures_to_their_own_ranges() {
    let attempts = Cell::new(0);
    let (_rig, draft) =
        scripted_draft("failed-mark", 7, b"abc", move |bytes| {
            let range: view::Range = decode(bytes).unwrap();
            attempts.set(attempts.get() + 1);
            match attempts.get() {
                1 | 3 => Reply::err(Error::Busy),
                2 => Reply::err(Error::NoSpace),
                4 => Reply::err(Error::Unsupported),
                _ => marks(range.from, 1, true),
            }
        });
    assert_eq!(decorations(&draft, 0, 1), Err(Error::Busy));
    assert_eq!(decorations(&draft, 1, 2), Err(Error::Busy));
    assert_eq!(decorations(&draft, 1, 2), Err(Error::Busy));
    assert_eq!(decorations(&draft, 2, 3), Err(Error::Busy));
    assert!(decorations(&draft, 2, 3).unwrap().settled);
    assert_eq!(decorations(&draft, 0, 1), Err(Error::NoSpace));
    assert_eq!(decorations(&draft, 1, 2), Err(Error::Unsupported));
    assert!(decorations(&draft, 0, 1).unwrap().settled);
    assert!(decorations(&draft, 1, 2).unwrap().settled);
}

#[test]
fn a_new_edit_releases_an_unfinished_query_and_old_captures() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let calls = seen.clone();
    let (_rig, draft) =
        scripted_draft("release-edit", 7, b"abcd", move |bytes| {
            let range: view::Range = decode(bytes).unwrap();
            let mut calls = calls.borrow_mut();
            calls.push(range.from);
            match calls.len() {
                1 => marks(range.from, 1, true),
                2 => marks(range.from, 1, false),
                _ => marks(range.from, 2, true),
            }
        });
    assert_eq!(decorations(&draft, 0, 1).unwrap().generation, 1);
    assert!(!decorations(&draft, 1, 2).unwrap().settled);
    draft.edit(0, 1, "X");
    assert_eq!(decorations(&draft, 2, 3).unwrap().items[0].at, 2);
    assert_eq!(decorations(&draft, 0, 1).unwrap().generation, 2);
    assert_eq!(decorations(&draft, 0, 1).unwrap().generation, 2);
    assert_eq!(*seen.borrow(), [0, 1, 2, 0]);
}

fn failure_after_turnover(successes: u64) {
    let attempts = Rc::new(Cell::new(0));
    let seen = attempts.clone();
    let fixture_name = format!("late-failure-{successes}");
    let (_rig, draft) =
        scripted_draft(&fixture_name, 7, &[b'x'; 12], move |bytes| {
            let range: view::Range = decode(bytes).unwrap();
            seen.set(seen.get() + 1);
            match seen.get() {
                1 => Reply::err(Error::Busy),
                2 => Reply::err(Error::NoSpace),
                _ => marks(range.from, 1, true),
            }
        });
    assert_eq!(decorations(&draft, 0, 1), Err(Error::Busy));
    assert_eq!(decorations(&draft, 1, 2), Err(Error::Busy));
    for start in 2..successes + 2 {
        let exact = decorations(&draft, start, start + 1).unwrap();
        assert!(exact.settled);
        assert_eq!(exact.items[0].at, start);
    }
    assert_eq!(decorations(&draft, 0, 1), Err(Error::NoSpace));
    assert_eq!(attempts.get(), successes + 2);
    assert_eq!(decorations(&draft, 1, 2).unwrap().items[0].at, 1);
    assert_eq!(decorations(&draft, 0, 1).unwrap().items[0].at, 0);
    assert_eq!(attempts.get(), successes + 4);
}

#[test]
fn a_waiting_failure_survives_seven_other_answers() {
    failure_after_turnover(7);
}

#[test]
fn a_waiting_failure_survives_eight_other_answers() {
    failure_after_turnover(8);
}

#[test]
fn a_new_revision_drops_a_waiting_failure() {
    let attempts = Cell::new(0);
    let (_rig, draft) = scripted_draft("failure-edit", 7, b"abc", move |_| {
        attempts.set(attempts.get() + 1);
        match attempts.get() {
            1 => Reply::err(Error::Busy),
            2 => Reply::err(Error::NoSpace),
            _ => marks(0, 2, true),
        }
    });
    assert_eq!(decorations(&draft, 0, 1), Err(Error::Busy));
    assert_eq!(decorations(&draft, 1, 2), Err(Error::Busy));
    draft.edit(0, 1, "X");
    assert_eq!(decorations(&draft, 0, 1).unwrap().generation, 2);
}

#[test]
fn abandoned_failures_leave_room_and_report_the_oldest_at_the_bound() {
    use reovim_sdk::{cell, log};

    let attempts = Cell::new(0);
    let (_rig, draft) =
        scripted_draft("forgotten-failure", 7, &[b'x'; 16], move |bytes| {
            let range: view::Range = decode(bytes).unwrap();
            attempts.set(attempts.get() + 1);
            match attempts.get() {
                2 => Reply::err(Error::NoSpace),
                1..=18 if attempts.get() % 2 == 1 => Reply::err(Error::Busy),
                1..=18 => Reply::err(Error::Unsupported),
                _ => marks(range.from, 1, true),
            }
        });
    let own = draft.host.own();
    let rd = cell::resolve(&own, super::Rd(0), "/sys/log").unwrap();
    let failures = || {
        log::parse(&ops::bytes(&own, rd).unwrap())
            .iter()
            .filter(|entry| entry.text().starts_with("syntax source="))
            .map(log::Entry::text)
            .collect::<Vec<_>>()
    };
    for i in 0..8 {
        assert_eq!(decorations(&draft, i, i + 1), Err(Error::Busy));
        assert_eq!(decorations(&draft, 15, 16), Err(Error::Busy));
    }
    assert_eq!(failures(), Vec::<String>::new());
    assert_eq!(decorations(&draft, 8, 9), Err(Error::Busy));
    assert_eq!(decorations(&draft, 15, 16), Err(Error::Busy));
    assert_eq!(decorations(&draft, 15, 16).unwrap().items[0].at, 15);
    assert_eq!(decorations(&draft, 0, 1).unwrap().items[0].at, 0);
    for i in 1..=8 {
        let answer = decorations(&draft, i, i + 1);
        assert_eq!(answer, Err(Error::Unsupported));
    }
    let log = failures();
    assert_eq!(log.len(), 1);
    assert!(log[0].ends_with("NoSpace"));
}
