//! An editor whose link breaks comes back while the server still counts
//! the old link as live: it hears the two on two threads.
use std::cell::{Cell, RefCell};

use super::quit_tests::{Peer, opened_editor};
use super::*;
use reovim_client::{Carrier, Client, Fault, Host};
use reovim_client_api::draft;
use reovim_client_tui::Tui;
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Calls, Error, Handle, Op, Reply, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{DISK_WAIT, Rig, finish_write, save_state, typed};
use reovim_sdk::ops;
use reovim_text_api::{SAVE_STATUS_BYTES, history, publish, text};

/// Whether a message is the one whose reply is to be lost.
type Picks = fn(&[u8]) -> bool;

#[derive(Default)]
struct Break {
    /// The reply to the next message this picks is lost.
    next: Cell<Option<Picks>>,
    /// Whether it comes, but cannot be read.
    garbled: Cell<bool>,
    /// For how long the server keeps the link that broke.
    stays: Cell<Duration>,
    /// The broken link, and until when it lives.
    old: Cell<Option<(u64, Instant)>>,
    /// How often `Connect` was refused.
    refused: Cell<u32>,
    /// Whether the lost request has its answer: a link that breaks once
    /// more before that ends.
    answered: Cell<bool>,
    /// How many replies were lost to the queue, and how many to a wait.
    lost: Cell<(u32, u32)>,
}

struct Returning {
    peer: Peer,
    broken: Rc<Break>,
    reply: Option<Result<Vec<u8>, Fault>>,
}

impl Returning {
    fn carried(&mut self, bytes: &[u8], owned: bool) -> Result<Vec<u8>, Fault> {
        let broken = &self.broken;
        if let Some((old, until)) = broken.old.get()
            && Instant::now() >= until
        {
            broken.old.set(None);
            self.peer.links.borrow_mut().ended(&self.peer.kernel, old);
        }
        let reply = self.peer.exchange(bytes)?;
        if editor_connection(bytes) {
            broken.refused.set(broken.refused.get() + u32::from(busy(&reply)));
        } else {
            broken.answered.set(true);
        }
        if broken.next.get().is_none_or(|picks| !picks(bytes)) {
            return Ok(reply);
        }
        broken.next.set(None);
        broken.answered.set(false);
        broken
            .old
            .set(Some((self.peer.id, Instant::now() + broken.stays.get())));
        let (queued, waited) = broken.lost.get();
        broken
            .lost
            .set((queued + u32::from(owned), waited + u32::from(!owned)));
        if broken.garbled.get() { Ok(vec![0xff]) } else { Err(Fault::Carrier) }
    }
}

fn busy(reply: &[u8]) -> bool {
    matches!(
        wire::decode(reply),
        Some((_, Message::Reply(Reply::Ready(Err(Error::Busy)))))
    )
}

impl Carrier for Returning {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.carried(bytes, false)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        self.reply = Some(self.carried(&bytes, true));
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        self.reply.take().transpose()
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        self.reconnect()
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.peer.id += 1;
        Ok(())
    }
}

struct Scene {
    rig: Rig,
    broken: Rc<Break>,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
    _modules: Box<dyn std::any::Any>,
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        rig.file("file", b"before\n");
        let (kernel, modules) = boot(rig.dir().to_str().unwrap(), &[], None)
            .unwrap_or_else(|error| panic!("{error}"));
        let (_sender, links) = super::tests::mailbox(2, &kernel);
        let links = Rc::new(RefCell::new(links));
        let peer = Peer { kernel, links, id: 1, turn: Box::new(|| {}) };
        let broken = Rc::new(Break::default());
        let link = Returning { peer, broken: broken.clone(), reply: None };
        let credential = b"tui:b".to_vec();
        let client =
            Client::connect(Box::new(link), credential, None, clock::now)
                .unwrap();
        let host = crate::client::over(client)
            .unwrap_or_else(|error| panic!("{error}"));
        let editor = Editor::new();
        let tui = opened_editor(&host, &rig, Some("file"), &editor);
        Self { rig, broken, host, editor, tui, _modules: Box::new(modules) }
    }

    /// `act`, with the reply to the first message `picks` takes lost.
    fn breaks(
        &mut self,
        stays: u64,
        picks: Picks,
        act: impl FnOnce(&mut Self),
    ) {
        let refused = self.broken.refused.get();
        self.broken.stays.set(Duration::from_millis(stays));
        self.broken.next.set(Some(picks));
        act(self);
        assert!(!self.host.wire().server_lost());
        assert!(self.broken.refused.get() > refused, "never refused");
    }

    /// `keys`, and turns until the editor owes nothing.
    fn types(&mut self, keys: &str) {
        typed(&mut self.tui, keys);
        self.turns(|scene| {
            scene.tui.tick().unwrap();
            !scene.editor.waiting()
        });
    }

    /// Turns until the link is whole and `done`.
    fn turns(&mut self, mut done: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + DISK_WAIT;
        while !done(self)
            || self.broken.next.get().is_some()
            || !self.broken.answered.get()
        {
            assert!(Instant::now() < end, "the link did not come back");
            self.host.poll_owned();
            self.host.serve();
        }
    }

    fn text(&mut self) -> String {
        self.tui.frame(80, 24).unwrap().lines[0].clone()
    }
}

fn any(_: &[u8]) -> bool {
    true
}

/// An edit is method 1 of `seen`, an undo or a redo is method 0.
fn seen_call(bytes: &[u8], wanted: u16) -> bool {
    matches!(
        wire::decode(bytes),
        Some((_, Message::Request(Op::Call { api, method, .. })))
            if api == reovim_text_api::seen::hash() && method == wanted
    )
}

fn edits(bytes: &[u8]) -> bool {
    seen_call(bytes, 1)
}

fn steps(bytes: &[u8]) -> bool {
    seen_call(bytes, 0)
}

/// Text, undo and a save are whole, each with its reply lost on the way
/// and the old link alive for `stays` milliseconds after.
fn comes_back(name: &str, stays: u64) {
    let mut scene = Scene::new(name);
    scene.breaks(stays, edits, |scene| scene.types("A after<Esc>"));
    assert_eq!(scene.text(), "before after");
    scene.breaks(stays, any, |scene| scene.types("A, last"));
    scene.types("<Esc>");
    assert_eq!(scene.text(), "before after, last");
    scene.breaks(stays, steps, |scene| scene.types("u"));
    assert_eq!(scene.text(), "before after");
    scene.breaks(stays, steps, |scene| scene.types("<C-r>"));
    assert_eq!(scene.text(), "before after, last");
    scene.breaks(stays, starts_save, |scene| scene.types(":w<CR>"));
    finish_write(&scene.host, &mut scene.tui);
    let state = save_state(&scene.host).unwrap();
    assert_eq!((state.phase.as_str(), state.error.as_str()), ("done", ""));
    assert_eq!(scene.rig.disk("file"), b"before after, last\n");
    scene.types("uu");
    assert_eq!(scene.text(), "before", "the history is as it was");
    let (queued, waited) = scene.broken.lost.get();
    assert_eq!((queued, waited), (0, 5));
}

#[test]
fn a_waiting_editor_comes_back_while_its_old_link_still_lives() {
    comes_back("rejoin-wait", 300);
}

#[test]
fn an_old_link_may_live_for_seconds() {
    comes_back("rejoin-long", 2_500);
}

/// What the queue asks of the open text, within a frame.
struct Queued<'a> {
    ctx: &'a dyn Calls,
    h: Handle,
}

impl Queued<'_> {
    fn text(&self) -> Vec<u8> {
        ops::read(self.ctx, self.h, 0, 64).unwrap()
    }

    fn appends(&self, scene: &mut Scene, more: &str) {
        let at = self.text().len() as u64 - 1;
        let edit = text::Edit { at, len: 0, text: more.into() };
        let mut ctx = self.ctx;
        text::Call(&mut ctx, self.h).replace(edit).unwrap();
        scene.turns(|_| {
            let mut ctx = self.ctx;
            let mut draft = draft::Call(&mut ctx, self.h);
            draft.sync().unwrap();
            !draft.status().unwrap().pending
        });
    }

    /// An undo is method 2 of `history`, a redo is method 3.
    fn steps(&self, scene: &mut Scene, method: u16) {
        let api = history::hash();
        let step = Op::Call { h: self.h, api, method, input: Vec::new() };
        let Reply::Pending(token) = self.ctx.submit(step) else {
            panic!("the step did not go to the queue");
        };
        scene.turns(|_| match self.ctx.submit(Op::Ask { token }) {
            Reply::Pending(_) => false,
            Reply::Ready(result) => result.is_ok() || panic!("{result:?}"),
        });
    }

    fn saves(&self, scene: &mut Scene) {
        let mut ctx = self.ctx;
        let job = publish::Call(&mut ctx, self.h).start_save(0).unwrap();
        let held = self.ctx.open(job, Rights::READ).unwrap();
        scene.turns(|_| {
            let bytes =
                ops::read(self.ctx, held, 0, SAVE_STATUS_BYTES).unwrap();
            let status: publish::Status = reovim_sdk::decode(&bytes).unwrap();
            assert_eq!(status.error, "");
            status.done
        });
    }
}

fn queue_comes_back(name: &str, garbled: bool) {
    const STAYS: u64 = 300;
    let mut scene = Scene::new(name);
    scene.broken.garbled.set(garbled);
    let host = scene.host.clone();
    let ctx = host.own();
    let rights = Rights::READ.union(Rights::WRITE);
    let h = ctx.open(scene.tui.over().unwrap(), rights).unwrap();
    let queue = Queued { ctx: &ctx, h };
    let frame = host.wire().frame_scope();
    scene.breaks(STAYS, edits, |scene| queue.appends(scene, " after"));
    assert_eq!(queue.text(), b"before after\n");
    scene.breaks(STAYS, steps, |scene| queue.steps(scene, 2));
    assert_eq!(queue.text(), b"before\n");
    scene.breaks(STAYS, steps, |scene| queue.steps(scene, 3));
    assert_eq!(queue.text(), b"before after\n");
    scene.breaks(STAYS, starts_save, |scene| queue.saves(scene));
    assert_eq!(scene.rig.disk("file"), b"before after\n");
    queue.steps(&mut scene, 2);
    assert_eq!(queue.text(), b"before\n", "the history is as it was");
    assert_eq!(scene.broken.lost.get(), (4, 0));
    drop(frame);
}

#[test]
fn a_queued_request_comes_back_while_its_old_link_still_lives() {
    queue_comes_back("rejoin-queue", false);
}

#[test]
fn a_queued_request_with_a_broken_reply_comes_back() {
    queue_comes_back("rejoin-garbled", true);
}
