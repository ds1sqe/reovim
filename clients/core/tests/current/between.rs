//! Another Client's edit while a draft reads the shared text.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use reovim_client_api::{draft, outside};
use reovim_kernel_interface::{Calls, Handle, Op, Rights};
use reovim_text_api::{bytes, text};

use super::super::{Client, Error, Rd, decode, encode, ops};
use super::{Draft, Drafts, Rig, history_of};

/// The requests for text that the second Client made, and the edits that
/// the first one puts right behind the server's answers to them.
#[derive(Default)]
struct Plan {
    asked: Cell<u32>,
    every: Cell<u32>,
    left: Cell<u32>,
}

impl Plan {
    /// The peer edits after each `every`th request, `edits` times.
    fn set(&self, every: u32, edits: u32) {
        self.asked.set(0);
        self.every.set(every);
        self.left.set(edits);
    }

    fn due(&self) -> bool {
        self.asked.set(self.asked.get() + 1);
        let due = self.left.get() > 0
            && self.asked.get().is_multiple_of(self.every.get());
        self.left.set(self.left.get() - u32::from(due));
        due
    }

    /// The peer's own requests come through here as well.
    fn after(&self, op: &Op, peer: &RefCell<Client>, over: Rd) {
        let text = match op {
            Op::Read { .. } => true,
            Op::Call { api, .. } => *api == bytes::hash(),
            _ => false,
        };
        if let Ok(mut peer) = peer.try_borrow_mut()
            && text
            && self.due()
        {
            insert(&mut peer, over, "Z");
        }
    }
}

/// A file that two Clients show.
struct Between {
    peer: Rc<RefCell<Client>>,
    plan: Rc<Plan>,
    it: Drafts,
    note: Rd,
    over: Rd,
}

impl Between {
    fn new(rig: &Rig, content: &str) -> Self {
        rig.file("note", content.as_bytes());
        let mut peer = rig.client();
        let note = peer.resolve("/module/fs/root/note").unwrap();
        let first = Drafts::over(rig);
        let over = first.points(first.open(note), "over");
        let it = Drafts::over(rig);
        let (peer, plan) = (Rc::new(RefCell::new(peer)), Rc::<Plan>::default());
        let (by, plans) = (peer.clone(), plan.clone());
        rig.observe(move |op| plans.after(op, &by, over));
        Self { peer, plan, it, note, over }
    }

    fn shared(&self) -> Vec<u8> {
        self.peer.borrow_mut().read_all(self.over).unwrap()
    }

    /// An edit of what the draft shows lands where it was made, or nowhere.
    /// Whether it landed.
    fn pairs(&self, draft: Draft, content: &str) -> bool {
        self.plan.set(1, 0);
        let (shown, shared) = (self.it.bytes(draft.rd), self.shared());
        let typed = shown.iter().take_while(|&&byte| byte == b'Z').count();
        assert_eq!(&shown[typed..], content.as_bytes(), "somebody wrote it");
        let head = history_of(&mut self.peer.borrow_mut(), self.over).head;
        let same = self.it.tree(draft).head == head;
        assert_eq!(shown == shared, same, "the text of its head");
        let at = shown.len() - "two\n".len();
        self.it.edit(draft, at as u64, 0, "hey").unwrap();
        if same {
            self.it.sync(draft).unwrap();
            assert!(self.shared().ends_with(b"\nheytwo\n"));
        } else {
            assert_eq!(self.it.synced(draft), Err(Error::Stale));
            assert_eq!(self.shared(), shared);
        }
        same
    }
}

fn insert(peer: &mut Client, over: Rd, typed: &str) {
    let edit = text::Edit { at: 0, len: 0, text: typed.into() };
    peer.call_by_name(over, "replace", encode(&edit)).unwrap();
}

/// A text that one request reads, and one that takes three.
fn texts() -> [String; 2] {
    ["one\ntwo\n".into(), "one\n".repeat(40_000) + "two\n"]
}

/// `read` makes the draft read the text, beside one edit after each of its
/// requests in turn. How often it had the newest text.
fn beside(name: &str, read: impl Fn(&Between) -> Draft) -> usize {
    let mut newest = 0;
    for content in texts() {
        for nth in 1..=6 {
            let rig = Rig::new(name);
            let b = Between::new(&rig, &content);
            b.plan.set(nth, 1);
            let draft = read(&b);
            newest += usize::from(b.pairs(draft, &content));
        }
    }
    newest
}

#[test]
fn a_reload_takes_a_text_and_its_own_head() {
    let newest = beside("between-reload", |b| {
        let (every, edits) = (b.plan.every.get(), b.plan.left.replace(0));
        let draft = b.it.open(b.note);
        b.plan.set(every, edits);
        b.it.reload(draft).unwrap();
        draft
    });
    // All but an edit after the last piece, which came too late.
    assert_eq!(newest, 10);
}

#[test]
fn an_undo_takes_a_text_and_its_own_head() {
    let newest = beside("between-undo", |b| {
        let (every, edits) = (b.plan.every.get(), b.plan.left.replace(0));
        let draft = b.it.open(b.note);
        b.it.edit(draft, 0, 0, "A").unwrap();
        b.it.sync(draft).unwrap();
        b.plan.set(every, edits);
        b.it.walk(draft, true).unwrap();
        draft
    });
    assert_eq!(newest, 10);
}

#[test]
fn an_opened_file_takes_a_text_and_its_own_head() {
    let newest = beside("between-open", |b| b.it.open(b.note));
    assert!(newest >= 8, "{newest}");
}

/// The read ends all the same. No edit goes down from a text that may not
/// be the one of the head, and a text of several revisions replaces none.
#[test]
fn a_peer_who_never_rests_leaves_a_draft_that_is_behind() {
    let stands = [Ok(true), Err(Error::Unsupported)];
    for (content, stands) in texts().iter().zip(stands) {
        let rig = Rig::new("between-always");
        let b = Between::new(&rig, content);
        b.plan.set(1, u32::MAX);
        let draft = b.it.open(b.note);
        let refused = || {
            b.plan.set(1, 0);
            let shared = b.shared();
            assert!(b.it.bytes(draft.rd).starts_with(b"Z"));
            b.it.edit(draft, 0, 0, "hey").unwrap();
            assert_eq!(b.it.synced(draft), Err(Error::Stale));
            assert_eq!(b.shared(), shared);
            let over =
                b.it.on(|ctx| outside::Call(ctx, draft.h).can_overwrite());
            assert_eq!(over, stands);
        };
        refused();
        b.plan.set(1, u32::MAX);
        b.it.reload(draft).unwrap();
        refused();
        // Beside a peer who rests, a reload brings text and head together.
        b.it.reload(draft).unwrap();
        assert!(b.pairs(draft, content));
    }
}

/// What a peer spoils of a long read costs a bounded number of requests.
#[test]
fn a_busy_peer_makes_a_long_read_only_so_much_longer() {
    let rig = Rig::new("between-long");
    let content = "one\n".repeat(1 << 21) + "two\n";
    let b = Between::new(&rig, &content);
    let draft = b.it.open(b.note);
    let reload = |every, edits| {
        b.plan.set(every, edits);
        b.it.reload(draft).unwrap();
        b.plan.asked.get()
    };
    let quiet = reload(1, 0);
    assert_eq!(quiet, 130, "the length and 129 pieces");
    for every in [1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 128] {
        let asked = reload(every, u32::MAX);
        assert!(asked <= quiet + 90, "{asked} beside one edit in {every}");
    }
    reload(1, 0);
    assert!(b.pairs(draft, &content));
}

/// What `:w!` would go over is looked at before W12 offers it. That ends
/// beside a peer who never rests.
#[test]
fn a_look_at_the_shared_text_ends_beside_a_peer_who_never_rests() {
    let long = "é\n".repeat(50_000);
    for (content, edits, most, stands) in [
        // Each edit could make a read without a bound one request longer.
        ("é\n", 500, 1, Ok(true)),
        // One edit behind the first piece, which ends inside a letter.
        (&*long, 1, 7, Ok(true)),
        (&*long, 500, 30, Err(Error::Busy)),
    ] {
        let rig = Rig::new("between-look");
        let b = Between::new(&rig, content);
        b.plan.set(1, 0);
        let draft = b.it.open(b.note);
        insert(&mut b.peer.borrow_mut(), b.over, "ZZZ");
        let look =
            || b.it.on(|ctx| outside::Call(ctx, draft.h).can_overwrite());
        b.plan.set(1, edits);
        assert_eq!(look(), stands, "{} bytes", content.len());
        let asked = b.plan.asked.get();
        assert!(asked <= most, "{asked} requests for {}", content.len());
        b.plan.set(1, 0);
        assert_eq!(look(), Ok(true), "the peer rests");
    }
}

fn finished(b: &Between, job: Handle) -> String {
    loop {
        let status = ops::read(&b.it.calls(), job, 0, 128).unwrap();
        let status: draft::Refresh = decode(&status).unwrap();
        if status.done {
            return status.error;
        }
    }
}

/// `:checktime` and `:e` load a changed file in steps. An edit between two
/// of them ends that with the old text, or the new one comes whole.
#[test]
fn a_changed_file_is_loaded_with_its_own_head_or_not() {
    let mut loaded = 0;
    for nth in 1..=20 {
        let rig = Rig::new("between-refresh");
        let b = Between::new(&rig, "one\ntwo\n");
        let draft = b.it.open(b.note);
        rig.file("note", b"new\ntwo\n");
        let expected =
            b.it.on(|ctx| draft::Call(ctx, draft.h).generation()).unwrap();
        b.plan.set(nth, 1);
        let job =
            b.it.on(|ctx| draft::Call(ctx, draft.h).refresh(expected)).unwrap();
        let job = b.it.calls().open(job, Rights::READ).unwrap();
        let error = finished(&b, job);
        let content =
            if error.is_empty() { "new\ntwo\n" } else { "one\ntwo\n" };
        b.pairs(draft, content);
        loaded += usize::from(error.is_empty());
    }
    assert!((1..20).contains(&loaded), "{loaded}");
}
