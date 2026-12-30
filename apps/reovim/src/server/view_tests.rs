//! A viewer can leave while its read and wire observation remain held.

use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::tui::history_tests::{CHILD, SOCKET, Session, launch};
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Flags, Module, Rd, Token,
};

const TEST: &str =
    "server::view_tests::a_viewer_quits_before_its_held_read_is_released";
const HELD: Token = Token(331);

#[test]
fn a_viewer_quits_before_its_held_read_is_released() {
    if std::env::var_os(CHILD).is_some() {
        let socket = std::env::var(SOCKET).unwrap();
        crate::view::run(&socket, "/module/held", false)
            .unwrap_or_else(|error| panic!("{error}"));
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2"
    ));
    let artifacts = root.join("viewer-held-pty");
    std::fs::create_dir_all(&artifacts).unwrap();
    let socket = root.join(format!("viewer-{}.sock", std::process::id()));
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let source = HeldDisplay::new();
    let module =
        kernel.load("held", source.clone(), vec![source.clone()]).unwrap();
    let mut links = Links::listen(socket.to_str().unwrap(), None, &kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let session = Session(format!("reovim-viewer-{}", std::process::id()));
    launch(&session, &socket, &artifacts, TEST);
    session.run(&[
        "set-window-option",
        "-t",
        "history",
        "remain-on-exit",
        "on",
    ]);
    hold_observation(&mut links, &kernel, &source);
    let cookie = source.text.get().0;
    assert!(source.opened.borrow().contains(&cookie));
    assert!(source.watched.get());
    session.run(&["send-keys", "-t", "history", "-l", "--", "q"]);
    exited(&session);
    assert!(source.waiting.get(), "the provider read completed before q");
    assert!(source.opened.borrow().contains(&cookie));
    release_caller(&mut links, &kernel, &source);
    assert!(!source.watched.get());
    assert!(!source.opened.borrow().contains(&cookie));
    assert_eq!(
        kernel.calls(module).done(HELD, Ok(Out::Bytes(Vec::new()))),
        Err(Error::Invalid)
    );
}

fn hold_observation(links: &mut Links, kernel: &Kernel, source: &HeldDisplay) {
    let began = Instant::now();
    let end = began + Duration::from_secs(15);
    let mut trace = Vec::new();
    loop {
        assert!(
            Instant::now() < end,
            "viewer never reached its held read: {trace:?}"
        );
        if !links.has_message() {
            thread::yield_now();
            continue;
        }
        if source.waiting.get() && queued_ask(links) {
            return;
        }
        assert!(trace.len() < 128, "viewer setup exceeded its message bound");
        trace.push((began.elapsed(), queued_message(links)));
        links.step(kernel, Some(Duration::ZERO));
    }
}

fn queued_message(links: &Links) -> Option<Message> {
    let Some(Inbound::Request { bytes, .. }) = &links.queued else {
        return None;
    };
    wire::decode(bytes).map(|(_, message)| message)
}

fn queued_ask(links: &Links) -> bool {
    let Some(Inbound::Request { bytes, .. }) = &links.queued else {
        return false;
    };
    matches!(wire::decode(bytes), Some((_, Message::Request(Op::Ask { .. }))))
}

fn exited(session: &Session) {
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        let state = session.output(&[
            "display-message",
            "-p",
            "-t",
            "history",
            "#{pane_dead} #{pane_dead_status}",
        ]);
        // tmux sees the terminal close before it has the exit code.
        if state.starts_with(b"1 ") && state != b"1 \n" {
            assert_eq!(state, b"1 0\n");
            return;
        }
        assert!(Instant::now() < end, "q waited for the held wire observation");
        thread::sleep(Duration::from_millis(2));
    }
}

fn release_caller(links: &mut Links, kernel: &Kernel, source: &HeldDisplay) {
    let end = Instant::now() + Duration::from_secs(2);
    while source.waiting.get() {
        assert!(Instant::now() < end, "anonymous caller retained its cookie");
        links.step(kernel, Some(Duration::from_millis(10)));
    }
}

struct HeldDisplay {
    text: Cell<Rd>,
    opened: RefCell<BTreeSet<u64>>,
    watched: Cell<bool>,
    waiting: Cell<bool>,
}

impl HeldDisplay {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            text: Cell::new(Rd(0)),
            opened: RefCell::new(BTreeSet::new()),
            watched: Cell::new(false),
            waiting: Cell::new(false),
        })
    }
}

impl Module for HeldDisplay {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let text = ctx.register(DriverId(0), home, Some("text"))?;
        ctx.report(text, Flags::READ, &[])?;
        self.text.set(text);
        let info = ctx.register(DriverId(0), home, Some("info"))?;
        ctx.report(info, Flags::READ.union(Flags::CONTAINER), &[])?;
        let cols = ctx.register(DriverId(0), info, Some("cols"))?;
        ctx.report(cols, Flags::READ, &[])
    }
}

impl Driver for HeldDisplay {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        assert!(self.opened.borrow_mut().insert(rd.0));
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        cookie: u64,
        _: u64,
        _: usize,
    ) -> Reply<Vec<u8>> {
        assert!(self.opened.borrow().contains(&cookie));
        assert_eq!(cookie, self.text.get().0);
        self.waiting.set(true);
        Reply::Pending(HELD)
    }

    fn watch(&self, _: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        assert_eq!(rd, self.text.get());
        self.watched.set(on);
        Reply::ok(())
    }

    fn close(&self, _: &dyn Calls, cookie: u64) -> Reply<()> {
        assert!(self.opened.borrow_mut().remove(&cookie));
        self.waiting.set(false);
        Reply::ok(())
    }
}
