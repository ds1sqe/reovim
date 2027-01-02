//! Requests that share one wait, and a link that breaks under them.
use std::cell::{Cell, RefCell};

use super::quit_tests::{Peer, opened_editor};
use super::*;
use reovim_client::{Carrier, Client, Fault, Host};
use reovim_kernel_interface::{Calls, Error, Op, Out, Reply, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::Rig;
use reovim_sdk::{cell, encode, ops, walk::ROOT};
use reovim_text_api::{open, text};

/// What a link did, and is to do.
#[derive(Default)]
struct Seen {
    /// How often the Client waited.
    waits: Cell<usize>,
    /// Of the next requests that go out together so many reach the server,
    /// and so many of its answers come back before the link ends.
    cut: Cell<Option<(usize, usize)>>,
}

struct Carried {
    peer: Peer,
    seen: Rc<Seen>,
}

impl Carrier for Carried {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.seen.waits.set(self.seen.waits.get() + 1);
        self.peer.exchange(bytes)
    }

    fn exchange_all(
        &mut self,
        frames: &[Vec<u8>],
    ) -> Vec<Result<Vec<u8>, Fault>> {
        self.seen.waits.set(self.seen.waits.get() + 1);
        let cut = self.seen.cut.take();
        let (done, told) = cut.unwrap_or((frames.len(), frames.len()));
        let mut replies = Vec::new();
        for frame in &frames[..done] {
            replies.push(self.peer.exchange(frame));
        }
        if cut.is_some() {
            replies.truncate(told);
            replies.push(Err(Fault::Carrier));
            let mut links = self.peer.links.borrow_mut();
            links.ended(&self.peer.kernel, self.peer.id);
        }
        replies
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.peer.id += 1;
        Ok(())
    }
}

/// An editor's Client over a server with one file in its root.
fn linked(
    name: &str,
    content: &[u8],
) -> (Rig, Rc<Host>, Rc<Seen>, Box<dyn std::any::Any>) {
    let rig = Rig::new(name);
    rig.file("file", content);
    let (kernel, modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(2, &kernel);
    let links = Rc::new(RefCell::new(links));
    let peer = Peer { kernel, links, id: 1, turn: Box::new(|| {}) };
    let seen = Rc::new(Seen::default());
    let link = Carried { peer, seen: seen.clone() };
    let client =
        Client::connect(Box::new(link), b"tui:t".to_vec(), None, clock::now)
            .unwrap();
    let host =
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"));
    (rig, host, seen, Box::new(modules))
}

/// Wherever the link ends, each of the requests is done once and its
/// caller gets the answer to it.
#[test]
fn a_link_that_breaks_under_several_requests_does_each_of_them_once() {
    for done in 0..=6 {
        // The last answer is always lost: with all there, nothing is.
        for told in 0..=done.min(5) {
            cut_after(done, told);
        }
    }
}

fn cut_after(done: usize, told: usize) {
    let name = format!("together-cut-{done}-{told}");
    let (_rig, host, seen, _modules) = linked(&name, b"text\n");
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(&mut ctx, h).open(file).unwrap();
    let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE)).unwrap();
    let types = |typed: &str| Op::Call {
        h,
        api: text::hash(),
        method: 0,
        input: encode(&text::Edit { at: 0, len: 0, text: typed.into() }),
    };
    let reads = || Op::Read { h, at: 0, len: 64 };
    let asked =
        vec![types("a"), reads(), types("b"), reads(), types("c"), reads()];
    seen.cut.set(Some((done, told)));
    let replies = ctx.together(asked);
    assert!(seen.cut.get().is_none(), "{done} {told}: the link broke");
    let text = |text: &str| Reply::ok(Out::Bytes(text.into()));
    let edited = || Reply::ok(Out::Bytes(Vec::new()));
    assert_eq!(
        replies,
        [
            edited(),
            text("atext\n"),
            edited(),
            text("batext\n"),
            edited(),
            text("cbatext\n"),
        ],
        "{done} {told}"
    );
    assert_eq!(ops::read(ctx, h, 0, 64).unwrap(), b"cbatext\n");
}

/// One that is refused takes none of the others with it.
#[test]
fn each_of_several_requests_has_its_own_answer() {
    let (_rig, host, seen, _modules) = linked("together-own", b"text\n");
    let ctx = host.own();
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/file").unwrap();
    let root = ops::parent(&ctx, file).unwrap();
    let gone = reovim_kernel_interface::Rd(1 << 40);
    let waits = seen.waits.get();
    let replies = ctx.together(vec![
        Op::Parent { rd: file },
        Op::Parent { rd: gone },
        Op::Info { rd: root },
        Op::Open { rd: gone, rights: Rights::READ },
        Op::Open { rd: file, rights: Rights::READ },
    ]);
    assert_eq!(seen.waits.get(), waits + 1, "one wait for all");
    assert_eq!(replies[0], Reply::ok(Out::Rd(root)));
    assert!(matches!(replies[1], Reply::Ready(Err(Error::Invalid))));
    let Reply::Ready(Ok(Out::Info(info))) = &replies[2] else {
        panic!("{replies:?}");
    };
    assert_eq!(info.name.as_deref(), Some("root"));
    assert!(matches!(replies[3], Reply::Ready(Err(Error::Invalid))));
    let Reply::Ready(Ok(Out::Handle(h))) = replies[4] else {
        panic!("{replies:?}");
    };
    assert_eq!(ops::read(&ctx, h, 0, 8).unwrap(), b"text\n");
    ops::close(&ctx, h).unwrap();
}

/// A request that is too long to send does not have the others made again.
#[test]
fn a_request_that_cannot_be_sent_has_none_done_twice() {
    let (_rig, host, _seen, _modules) = linked("together-long-one", b"text\n");
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let file = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let buffer = open::Call(&mut ctx, h).open(file).unwrap();
    let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE)).unwrap();
    let types = |text: String| Op::Call {
        h,
        api: text::hash(),
        method: 0,
        input: encode(&text::Edit { at: 0, len: 0, text }),
    };
    let long = "l".repeat(MAX_FRAME_BYTES);
    let replies =
        ctx.together(vec![types("a".into()), types(long), types("b".into())]);
    let done = Reply::ok(Out::Bytes(Vec::new()));
    assert_eq!((&replies[0], &replies[2]), (&done, &done));
    assert!(matches!(replies[1], Reply::Ready(Err(Error::Invalid))));
    assert_eq!(ops::read(ctx, h, 0, 64).unwrap(), b"batext\n");
}

/// Of two equal questions in a start the second knows its answer. What came
/// for it must not answer a later question.
#[test]
fn an_answer_that_nobody_took_answers_no_later_question() {
    let (_rig, host, seen, _modules) = linked("together-twice", b"text\n");
    let ctx = host.own();
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/file").unwrap();
    host.ask_once();
    let _ = ctx.together(vec![Op::Info { rd: file }, Op::Info { rd: file }]);
    host.shown();
    let waits = seen.waits.get();
    ops::info(&ctx, file).unwrap();
    assert_eq!(seen.waits.get(), waits + 1, "the server is asked");
}

/// The name and the parent of each step share a wait.
#[test]
fn a_path_costs_one_wait_for_each_of_its_names() {
    let (_rig, host, seen, _modules) = linked("together-path", b"text\n");
    let ctx = host.own();
    let file = cell::resolve(&ctx, ROOT, "/module/fs/root/file").unwrap();
    let waits = seen.waits.get();
    assert_eq!(ops::where_is(&ctx, file).unwrap(), "/module/fs/root/file");
    assert_eq!(seen.waits.get(), waits + 4);
}

/// What a start closes goes with its next request, at the latest with the
/// end of the start, and also where the link breaks under it.
#[test]
fn what_a_start_closes_is_closed_at_the_server() {
    for cut in [None, Some((0, 0)), Some((1, 0))] {
        let name = format!("together-close-{}", cut.map_or(2, |(n, _)| n));
        let (_rig, host, seen, _modules) = linked(&name, b"text\n");
        let ctx = host.own();
        let file = cell::resolve(&ctx, ROOT, "/module/fs/root/file").unwrap();
        host.ask_once();
        let h = ctx.open(file, Rights::READ).unwrap();
        let waits = seen.waits.get();
        ops::close(&ctx, h).unwrap();
        assert_eq!(seen.waits.get(), waits, "nobody waits for it");
        seen.cut.set(cut);
        host.shown();
        assert!(seen.waits.get() > waits && seen.cut.get().is_none());
        assert!(!host.wire().server_lost());
        assert!(ops::read(&ctx, h, 0, 8).is_err(), "{cut:?}: still open");
        assert!(ctx.open(file, Rights::READ).is_ok());
    }
}

/// How often an editor waits for the server before it shows `content`.
fn waits(name: &str, content: &[u8]) -> usize {
    let (rig, host, seen, _modules) = linked(name, content);
    let before = seen.waits.get();
    host.ask_once();
    let _tui = opened_editor(&host, &rig, Some("file"), &Editor::new());
    seen.waits.get() - before
}

/// Over a slow link each of these is a time there and back.
#[test]
fn the_pieces_of_a_long_file_share_their_waits() {
    let short = waits("together-short", b"text\n");
    let long = waits("together-long", "text\n".repeat(600_000).as_bytes());
    assert!(long <= short + 1, "46 pieces: {long} and {short}");
    assert!(short <= 35, "{short}");
}
