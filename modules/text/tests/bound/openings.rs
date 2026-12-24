//! A state that was unsaved when a link's handle was opened on it is
//! kept until that handle closes or a save moves the published one.

use super::super::{
    DONE, Error, Handle, Op, Out, Rd, Reply, Rig, Rights, encode, raw_replace,
};
use super::{INVALID, goto, reloaded};
use crate::bytes;
use reovim_text_api::recovery::{Guard, Restore, hash};

pub(super) const BOTH: Rights = Rights::READ.union(Rights::WRITE);
/// What a Client opens to have the head kept while its link lasts.
pub(super) const LINK: Rights = Rights::READ.union(Rights::LINK);

/// Five bytes a state and room for four.
pub(super) fn four(name: &str) -> (Rig, Rd, Rd, Handle) {
    let rig = Rig::with_limit(name, 20);
    let source = rig.file("f", b"00001");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, BOTH);
    (rig, source, buffer, h)
}

pub(super) fn ids(rig: &Rig, h: Handle) -> Vec<u64> {
    rig.tree(h).0.iter().map(|node| node.0).collect()
}

/// `count` edits, all taken.
pub(super) fn edits(rig: &Rig, h: Handle, count: u64) {
    for _ in 0..count {
        assert_eq!(rig.replace(h, 0, 1, "x"), DONE);
    }
}

pub(super) fn closed(rig: &Rig, h: Handle) {
    rig.ok(Op::Close { h });
}

#[test]
fn each_handle_keeps_what_it_was_opened_on_until_it_closes() {
    let (rig, _, buffer, h) = four("openings-close");
    edits(&rig, h, 1);
    let on_two = rig.open(buffer, LINK);
    let again = rig.open(buffer, LINK | Rights::WRITE);
    edits(&rig, h, 1);
    let on_three = rig.open(buffer, LINK);
    edits(&rig, again, 1);
    assert_eq!(ids(&rig, h), [1, 2, 3, 4]);
    let full = rig.replace(h, 0, 1, "x");
    assert_eq!(full, Reply::err(Error::NoSpace), "every state is kept");
    closed(&rig, on_two);
    let full = rig.replace(again, 0, 1, "x");
    assert_eq!(full, Reply::err(Error::NoSpace), "one more handle is on 2");
    closed(&rig, again);
    edits(&rig, h, 2);
    assert_eq!(ids(&rig, on_three), [1, 3, 5, 6]);
    assert_eq!(goto(&rig, h, 3), DONE);
    closed(&rig, on_three);
    assert_eq!(goto(&rig, h, 6), DONE);
    edits(&rig, h, 2);
    assert_eq!(ids(&rig, h), [1, 6, 7, 8]);
}

/// The end of a link closes its handles, whatever was left open, and
/// a named Client's too: the handle it keeps for its next link holds
/// no state, as that link may never come.
#[test]
fn a_link_that_ends_releases_what_was_opened_on_it() {
    use reovim_kernel_interface::wire::{Message, decode, encode};
    use reovim_kernel_runtime::{Connection, NoLoader};
    for credential in [b"".to_vec(), b"tui:1".to_vec()] {
        let (rig, _, buffer, h) = four("openings-ended");
        edits(&rig, h, 1);
        let mut link = Connection::new();
        let mut seq = 0;
        let mut send = |link: &mut Connection, message| {
            seq += 1;
            let reply =
                link.handle(&rig.kernel, &encode(seq, &message), &mut NoLoader);
            decode(&reply.unwrap()).unwrap().1
        };
        let connect =
            Message::Connect { credential: credential.clone(), session: None };
        send(&mut link, connect);
        for rights in [BOTH, LINK] {
            let open = Message::Request(Op::Open { rd: buffer, rights });
            let opened = send(&mut link, open);
            let made = matches!(
                opened,
                Message::Reply(Reply::Ready(Ok(Out::Handle(_))))
            );
            assert!(made, "{opened:?}");
        }
        edits(&rig, h, 3);
        assert_eq!(ids(&rig, h), [1, 2, 4, 5], "{credential:?}");
        link.end(&rig.kernel);
        edits(&rig, h, 1);
        assert_eq!(ids(&rig, h), [1, 4, 5, 6], "{credential:?}");
    }
}

/// A handle opened on a saved head keeps nothing: published is kept
/// as long as it is that, and no longer.
#[test]
fn a_publication_releases_every_opening_before_it() {
    for reload in [false, true] {
        let (rig, source, buffer, h) = four("openings-saved");
        let _clean = rig.open(buffer, LINK);
        edits(&rig, h, 1);
        let _unsaved = rig.open(buffer, LINK);
        if reload {
            rig.file("f", b"new");
            let guard = Guard { source, head: 2, published: 1 };
            assert_eq!(reloaded(&rig, h, 1, encode(&guard)).error, "");
        } else {
            edits(&rig, h, 1);
            let job = rig.start_save(h, 3);
            assert_eq!(rig.finish_save(job).error, "");
            closed(&rig, job);
        }
        edits(&rig, h, 6);
        let kept = ids(&rig, h);
        assert!(!kept.contains(&1) && !kept.contains(&2), "{kept:?}");
        assert!(kept.contains(&3), "{kept:?}");
    }
}

/// With kept states filling the budget no edit is taken, and a save
/// and a discard still are.
#[test]
fn a_budget_full_of_kept_states_still_saves_and_discards() {
    let (rig, source, buffer, h) = four("openings-full");
    for _ in 2..=4 {
        edits(&rig, h, 1);
        rig.open(buffer, LINK);
    }
    assert_eq!(rig.replace(h, 0, 1, "x"), Reply::err(Error::NoSpace));
    let back = |target, expected| {
        let guard = Guard { source, head: 4, published: 1 };
        let input = encode(&Restore { guard, target });
        let op = Op::Call { h, api: hash(), method: 2, input };
        assert_eq!(rig.submit(op), expected);
    };
    back(9, INVALID);
    back(2, DONE);
    assert_eq!(goto(&rig, h, 4), DONE);
    let job = rig.start_save(h, 4);
    assert_eq!(rig.finish_save(job).error, "");
    assert_eq!(rig.disk("f"), b"x0001");
    edits(&rig, h, 1);
}

/// A large file's states, and a second Buffer: each keeps its own.
#[test]
fn a_large_file_keeps_what_a_handle_was_opened_on() {
    let rig = Rig::new("openings-large");
    let (buffer, h) = rig.large();
    let edit = |head: u64, h| {
        let edits = vec![bytes::Edit { at: 0, len: 1, bytes: vec![b'x'] }];
        let made = raw_replace(&rig, h, head, edits);
        assert_eq!(made, Reply::ok(Out::Bytes(encode(&(head + 1)))));
    };
    edit(1, h);
    let on_two = rig.open(buffer, LINK | Rights::WRITE);
    (2..4097).for_each(|head| edit(head, on_two));
    assert_eq!(ids(&rig, h)[..3], [1, 2, 4]);
    let other = rig.open(rig.buffer(rig.file("f", b"")), BOTH);
    assert_eq!(rig.replace(other, 0, 0, "x"), DONE);
    closed(&rig, on_two);
    edit(4097, h);
    assert_eq!(ids(&rig, h)[..3], [1, 4, 5]);
    assert_eq!(rig.raw_read(h, 4098, 0, 2), b"xt");
}

/// What an editor asks before it leaves: which texts are not saved, and
/// how many links hold them.
#[test]
fn unsaved_texts_are_listed_with_the_links_that_hold_them() {
    use reovim_text_api::open::{Intent, Unsaved};
    let (rig, source, buffer, h) = four("openings-unsaved");
    let opener = rig.open(rig.open, BOTH);
    let list = || -> Vec<Unsaved> {
        match rig.call(opener, "open", 2, encode(&())) {
            Reply::Ready(Ok(Out::Bytes(bytes))) => {
                reovim_sdk::decode(&bytes).unwrap()
            }
            other => panic!("{other:?}"),
        }
    };
    let of = |buffer, source, path: &str, holders| Unsaved {
        buffer,
        source,
        path: path.into(),
        holders,
        saving: false,
    };
    let one = rig.open(buffer, LINK);
    assert_eq!(list(), []);
    edits(&rig, h, 1);
    assert_eq!(list(), [of(buffer, source, "", 1)]);
    let two = rig.open(buffer, LINK);
    assert_eq!(list(), [of(buffer, source, "", 2)]);
    closed(&rig, one);
    closed(&rig, two);
    assert_eq!(list(), [of(buffer, source, "", 0)], "text nobody holds");
    assert_eq!(goto(&rig, h, 1), DONE);
    assert_eq!(list(), []);

    // A file to be made: only its Client can reach the text.
    let made = rig.new_buffer();
    let write = rig.open(made, BOTH);
    assert_eq!(rig.replace(write, 0, 0, "x"), DONE);
    let held = rig.open(made, LINK);
    assert_eq!(list(), [], "a Buffer for no file");
    let intent = Intent { buffer: made, path: "new".into() };
    rig.call(opener, "open", 3, encode(&intent));
    assert_eq!(list(), [of(made, Rd::NONE, "new", 1)]);
    closed(&rig, held);
    assert_eq!(list(), []);
}

/// `leave` on a holder's handle, for `own` handles that go with it.
fn leave(rig: &Rig, h: Handle, own: u32) -> Result<bool, Error> {
    match rig.call(h, "leave", 0, encode(&own)) {
        Reply::Ready(Ok(Out::Bytes(bytes))) => {
            Ok(reovim_sdk::decode(&bytes).unwrap())
        }
        Reply::Ready(Err(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_last_holder_of_unsaved_text_may_not_leave() {
    let (rig, _, buffer, h) = four("openings-leave");
    let [one, two, three] = [(); 3].map(|()| rig.open(buffer, LINK));
    assert_eq!(leave(&rig, h, 1), Err(Error::Invalid), "it holds nothing");
    for who in [one, two, three] {
        assert_eq!(leave(&rig, who, 1), Ok(true), "the text is saved");
        assert_eq!(leave(&rig, who, 0), Ok(true));
    }
    edits(&rig, h, 1);
    for [a, b, c] in [[one, two, three], [three, two, one]] {
        assert_eq!(leave(&rig, a, 1), Ok(true));
        assert_eq!(leave(&rig, b, 1), Ok(true));
        assert_eq!(leave(&rig, c, 1), Ok(false), "nobody else stays");
        assert_eq!(leave(&rig, a, 1), Ok(true), "the refused one stays");
        // One that stays after all counts again.
        assert_eq!(leave(&rig, a, 0), Ok(true));
        assert_eq!(leave(&rig, c, 1), Ok(true));
        assert_eq!(leave(&rig, a, 1), Ok(false));
        assert_eq!(leave(&rig, b, 0), Ok(true));
        assert_eq!(leave(&rig, c, 0), Ok(true));
    }
    // Two of the three are of one Client.
    assert_eq!(leave(&rig, one, 2), Ok(true));
    assert_eq!(leave(&rig, three, 1), Ok(false));
    assert_eq!(leave(&rig, one, 0), Ok(true));
    assert_eq!(leave(&rig, three, 1), Ok(true));
    assert_eq!(leave(&rig, one, 2), Ok(false));
    // A mark goes with its handle, and so does a holder that stayed.
    closed(&rig, three);
    assert_eq!(leave(&rig, one, 1), Ok(true));
    closed(&rig, two);
    assert_eq!(leave(&rig, one, 1), Ok(false));
}

#[test]
fn text_for_a_new_file_is_listed_while_its_last_holder_stays() {
    let (rig, ..) = four("openings-leave-new");
    let made = rig.new_buffer();
    let write = rig.open(made, BOTH);
    assert_eq!(rig.replace(write, 0, 0, "x"), DONE);
    let [one, two] = [(); 2].map(|()| rig.open(made, LINK));
    assert_eq!(leave(&rig, one, 1), Ok(true));
    assert_eq!(leave(&rig, two, 1), Ok(false));
    closed(&rig, one);
    assert_eq!(leave(&rig, two, 1), Ok(false));
}
