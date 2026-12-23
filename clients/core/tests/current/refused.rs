//! What the Server has no room for is still the draft's, whole.

use super::super::{Draft, Drafts, Error, Server, flush_status};
use reovim_client_api::draft;

fn step(it: &Drafts, draft: Draft, back: bool) -> Result<bool, Error> {
    it.on(|ctx| draft::Call(ctx, draft.h).step(back))
}

/// More changes than one call carries, each refused: they go on as one,
/// and are stored whole once they fit.
#[test]
fn many_refused_changes_are_one_and_land_when_they_fit() {
    let server = Server::holding(1_000);
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    it.edit(draft, 0, 0, &"x".repeat(2_000)).unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    for at in 0..600 {
        it.edit(draft, at * 2, 0, "y").unwrap();
    }
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    let status = flush_status(&it, draft);
    assert_eq!((status.error.as_str(), status.pending), ("no space", false));
    let kept = format!("{}{}", "yx".repeat(600), "x".repeat(1_400));
    assert_eq!(it.bytes(draft.rd), kept.as_bytes());
    it.edit(draft, 10, 2_590, "").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(flush_status(&it, draft).error, "");
    let stored = server.client().read_all(over).unwrap();
    assert_eq!(stored, b"yxyxyxyxyx");
    assert!(!step(&it, draft, true).unwrap(), "the Server has it now");
}

/// A text longer than one edit may carry is refused, kept, and stepped.
#[test]
fn a_refused_text_of_megabytes_steps_back_and_on() {
    let server = Server::holding(1_000);
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    it.edit(draft, 0, 0, "small").unwrap();
    it.sync(draft).unwrap();
    let half = "é".repeat(400_000);
    for _ in 0..4 {
        it.edit(draft, 2, 0, &half).unwrap();
    }
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    let long = format!("sm{}all", half.repeat(4)).into_bytes();
    let same = it.bytes(draft.rd) == long;
    assert!(same);
    assert_eq!(it.sync(draft), Err(Error::NoSpace), "asked again");
    assert!(step(&it, draft, true).unwrap());
    assert_eq!(it.bytes(draft.rd), b"small");
    assert_eq!(flush_status(&it, draft).error, "");
    it.sync(draft).unwrap();
    assert!(step(&it, draft, false).unwrap());
    let same = it.bytes(draft.rd) == long;
    assert!(same);
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    // A new change ends the way on, and the ones before it still step.
    assert!(step(&it, draft, true).unwrap());
    it.edit(draft, 0, 0, &half).unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    assert!(!step(&it, draft, false).unwrap());
    assert!(step(&it, draft, true).unwrap());
    assert_eq!(it.bytes(draft.rd), b"small");
    assert!(!step(&it, draft, true).unwrap());
}

/// Changes at both ends of a big text go as what they are, not as all of
/// the text between them, and step back one at a time.
#[test]
fn refused_changes_far_apart_stay_apart() {
    let server = Server::holding(1_000);
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let text = "ab é ".repeat(2_000_000);
    it.edit(draft, 0, 0, &text[..600_000]).unwrap();
    for from in (600_000..text.len()).step_by(600_000) {
        let end = text.len().min(from + 600_000);
        it.edit(draft, from as u64, 0, &text[from..end]).unwrap();
    }
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    let first = it.bytes(draft.rd);
    let same = first == text.as_bytes();
    assert!(same);
    it.edit(draft, text.len() as u64, 0, "end").unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    it.edit(draft, 0, 1, "è").unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    for len in [text.len() + 3, text.len()] {
        assert!(step(&it, draft, true).unwrap());
        assert_eq!(it.bytes(draft.rd).len(), len);
        assert_eq!(it.sync(draft), Err(Error::NoSpace), "{len}");
        assert_eq!(it.bytes(draft.rd).len(), len, "one step, not all");
    }
    let same = it.bytes(draft.rd) == first;
    assert!(same);
}

/// A change taken back stands on the text it was made on; what is typed
/// further back is sent as it is there.
#[test]
fn a_change_taken_back_is_no_part_of_later_ones() {
    let server = Server::holding(1_000);
    let it = Drafts::hosted(server.host());
    let draft = it.scratch();
    let over = it.points(draft, "over");
    it.edit(draft, 0, 0, "first").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 0, 0, "second ").unwrap();
    it.sync(draft).unwrap();
    it.edit(draft, 0, 0, &"x".repeat(2_000)).unwrap();
    assert_eq!(it.sync(draft), Err(Error::NoSpace));
    assert!(step(&it, draft, true).unwrap());
    it.walk(draft, true).unwrap();
    assert_eq!(it.bytes(draft.rd), b"first");
    it.edit(draft, 0, 0, &"y".repeat(2_000)).unwrap();
    for _ in 0..600 {
        it.edit(draft, 0, 0, "z").unwrap();
    }
    it.edit(draft, 3, 2_597, "").unwrap();
    it.sync(draft).unwrap();
    assert_eq!(it.bytes(draft.rd), b"zzzfirst");
    let stored = server.client().read_all(over).unwrap();
    assert_eq!(stored, b"zzzfirst");
}
