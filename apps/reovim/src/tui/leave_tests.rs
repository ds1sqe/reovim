//! The wait for a let-go save after the terminal was given back. Each
//! event follows from the one before it: none is timed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use reovim_client::{Carrier, Client, Fault, Host};
use reovim_client_api::buffers;
use reovim_client_tui::{Step, Tui};
use reovim_host::{clock, link, term};
use reovim_kernel_interface::wire::{self, MAX_FRAME_BYTES, Message};
use reovim_kernel_interface::{Error, Op, Out, Reply};
use reovim_kernel_runtime::{Connection, Kernel};
use reovim_rig::{Rig, SaveSource, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

use super::history_tests::{ARTIFACTS, CHILD, Session, launch};
use super::{Editor, Fail, Links, finish_terminal};
use crate::server::{Files, boot};

/// What runs before each message of the editor. `false` cuts its link.
type Turn = Rc<RefCell<Box<dyn FnMut() -> bool>>>;

struct Link {
    kernel: Rc<Kernel>,
    connection: Connection,
    turn: Turn,
}

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        if !(self.turn.borrow_mut())() {
            return Err(Fault::Carrier);
        }
        self.kernel.poll_workers(8);
        self.connection
            .handle(&self.kernel, bytes, &mut Files::default())
            .ok_or(Fault::Carrier)
    }
}

/// An editor whose changed file is on a disk that waits for the test.
struct Scene {
    rig: Rig,
    kernel: Rc<Kernel>,
    disk: Rc<SaveSource>,
    turn: Turn,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Scene {
    fn new(name: &str) -> Self {
        let rig = Rig::new(name);
        let (kernel, _saves) = boot(rig.dir().to_str().unwrap(), &[], None)
            .unwrap_or_else(|error| panic!("{error}"));
        let disk = SaveSource::new(b"slow\n");
        let slow = disk.booted();
        kernel.load("slow", slow.module, slow.drivers).unwrap();
        let turn: Turn = Rc::new(RefCell::new(Box::new(|| true)));
        let link = Link {
            kernel: kernel.clone(),
            connection: Connection::new(),
            turn: turn.clone(),
        };
        let client =
            Client::connect(Box::new(link), Vec::new(), None, clock::now)
                .unwrap();
        let host = crate::client::over(client)
            .unwrap_or_else(|error| panic!("{error}"));
        let fipe = reovim_plugin_fipe::boot();
        host.load("fipe", fipe.module, fipe.drivers).unwrap();
        let editor = Editor::new();
        let used = editor.clone();
        let table: reovim_client::dev::Table =
            Box::new(move |_| Some(("vim".into(), used.booted())));
        let mut tui =
            opened(&host, table, rig.clipping(), "", None, None).unwrap();
        tui.frame(80, 24).unwrap();
        open(&host);
        typed(&mut tui, ":b1<CR>ix<Esc>");
        Self { rig, kernel, disk, turn, host, editor, tui }
    }

    /// Leave by `keys` during a write that Ctrl-C has let go.
    fn left(name: &str, keys: &str) -> Self {
        let mut scene = Self::new(name);
        typed(&mut scene.tui, ":w<CR><C-c>");
        assert!(scene.disk.started());
        assert!(matches!(typed(&mut scene.tui, keys), Step::Quit(_)));
        scene
    }

    /// Before each message from now on. The wait may not last for ever.
    fn each(&self, mut turn: impl FnMut() -> bool + 'static) {
        let mut left = 2000;
        *self.turn.borrow_mut() = Box::new(move || {
            left -= 1;
            assert!(left > 0, "still waiting");
            turn()
        });
    }

    fn finish(&self, links: Option<&RefCell<Links>>) -> Result<u8, Fail> {
        self.finish_on(links, &mut Vec::new())
    }

    fn finish_on(
        &self,
        links: Option<&RefCell<Links>>,
        terminal: &mut Vec<u8>,
    ) -> Result<u8, Fail> {
        finish_terminal(
            &self.host,
            &self.editor,
            links.map(|links| (links, &*self.kernel)),
            Ok(0),
            || Ok(()),
            terminal,
        )
    }
}

fn open(host: &Host) {
    let ctx = host.own();
    let mut caller = &ctx as &dyn reovim_client::Calls;
    let list = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let held =
        caller.open(list, reovim_kernel_interface::Rights::WRITE).unwrap();
    let file = cell::resolve(&ctx, ROOT, "/module/slow/file").unwrap();
    buffers::Call(&mut caller, held).open(file).unwrap();
    ops::close(&ctx, held).unwrap();
}

/// What the terminal gets when the disk answers after `messages`.
fn said_during_the_wait(name: &str, mut messages: i32) -> String {
    let scene = Scene::left(name, ":q!<CR>");
    let disk = scene.disk.clone();
    scene.each(move || {
        messages -= 1;
        if messages == 0 {
            disk.complete(Ok(()));
        }
        true
    });
    let mut terminal = Vec::new();
    let result = scene.finish_on(None, &mut terminal);
    assert!(matches!(result, Ok(0)), "{name}");
    assert_eq!(scene.disk.bytes(), b"xslow\n", "{name}");
    String::from_utf8(terminal).unwrap()
}

/// The editor has left the screen, and the process waits for the disk.
#[test]
fn a_long_wait_for_the_disk_names_the_file_on_the_terminal() {
    let line = "reovim: still saving \"module/slow/file\"\n";
    assert_eq!(said_during_the_wait("wait-says-slow", 600), line);
    assert_eq!(said_during_the_wait("wait-says-quick", 1), "");
}

/// The disk answers only once the attached Client is gone.
#[test]
fn a_bare_editor_lets_its_clients_go_before_it_waits() {
    let scene = Scene::left("clients-first", ":q!<CR>");
    let path = scene.rig.dir().join("s");
    let links = Links::listen(path.to_str().unwrap(), None, &scene.kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let links = Rc::new(RefCell::new(links));
    let (told, connected) = std::sync::mpsc::channel();
    let address = path.clone();
    let peer = std::thread::spawn(move || {
        let peer = link::open(address.to_str().unwrap()).unwrap();
        let send = |seq, message: &Message| {
            link::send(&peer, &wire::encode(seq, message), MAX_FRAME_BYTES)
        };
        send(1, &Message::Connect { credential: Vec::new(), session: None })
            .unwrap();
        link::recv(&peer, MAX_FRAME_BYTES).unwrap();
        told.send(()).unwrap();
        // As a Client at work, until the link ends.
        let mut seq = 2;
        let info = Message::Request(Op::Info { rd: ROOT });
        while send(seq, &info).is_ok()
            && link::recv(&peer, MAX_FRAME_BYTES).is_ok()
        {
            seq += 1;
        }
    });
    while connected.try_recv().is_err() {
        links.borrow_mut().step(&scene.kernel, Some(Duration::from_millis(1)));
    }
    let mut peer = Some(peer);
    let (disk, socket) = (scene.disk.clone(), path.clone());
    scene.each(move || {
        if disk.started() && !socket.exists() {
            // Another editor may take the name at once.
            std::fs::write(&socket, b"new").unwrap();
            peer.take().unwrap().join().unwrap();
            disk.complete(Ok(()));
        }
        true
    });
    // What the attached Client had in the tree goes with its link.
    let clients = || reovim_rig::listed(&scene.host, "/session").len();
    assert_eq!(clients(), 2);
    assert!(matches!(scene.finish(Some(&links)), Ok(0)));
    assert_eq!(scene.disk.bytes(), b"xslow\n");
    assert_eq!(clients(), 1);
    drop(links);
    assert_eq!(std::fs::read(path).unwrap(), b"new");
}

/// The disk answers only once another Client has its answer.
#[test]
fn an_editor_on_a_server_answers_the_others_during_its_wait() {
    let scene = Scene::left("wait-serves", ":q!<CR>");
    let kernel = scene.kernel.clone();
    let mut other = Connection::new();
    let mut ask = move |seq, message: &Message| {
        let bytes = wire::encode(seq, message);
        let reply = other.handle(&kernel, &bytes, &mut Files::default());
        match wire::decode(&reply.unwrap()) {
            Some((_, Message::Reply(reply))) => reply,
            other => panic!("{other:?}"),
        }
    };
    ask(1, &Message::Connect { credential: Vec::new(), session: None });
    let rd = scene.host.wire().cid();
    let lookup =
        |rd, name: &str| Message::Request(Op::Lookup { rd, name: name.into() });
    let Reply::Ready(Ok(Out::Rd(rd))) = ask(2, &lookup(rd, "self")) else {
        panic!("no root");
    };
    let reply = ask(3, &lookup(rd, "vim"));
    let Reply::Pending(token) = reply else {
        panic!("answered by nobody: {reply:?}");
    };
    let (disk, mut seq) = (scene.disk.clone(), 3);
    scene.each(move || {
        seq += 1;
        if disk.started()
            && let Reply::Ready(found) =
                ask(seq, &Message::Request(Op::Ask { token }))
        {
            assert!(matches!(found, Ok(Out::Rd(_))), "{found:?}");
            disk.complete(Ok(()));
        }
        true
    });
    assert!(matches!(scene.finish(None), Ok(0)));
}

#[test]
fn a_server_that_goes_during_the_wait_leaves_the_name_of_the_file() {
    let scene = Scene::left("wait-link-gone", ":q!<CR>");
    let looks = Cell::new(0);
    scene.each(move || {
        looks.set(looks.get() + 1);
        looks.get() < 20
    });
    let line = "link gone, not known whether \"module/slow/file\" was written";
    told(scene.finish(None), line);
}

fn told(left: Result<u8, Fail>, line: &str) {
    let Err(Fail::Typed(1, said)) = left else { panic!("no line, code 1") };
    assert!(said.starts_with(line), "{said}");
}

const FAILED: &str = "not written: \"module/slow/file\": E212: ";

/// The turn that takes the failure also runs the quit.
#[test]
fn a_failure_that_the_quit_overtakes_is_told_after_leaving() {
    for (keys, code) in [(":q!<CR>", 0), (":qa!<CR>", 0), (":cq<CR>", 1)] {
        let mut scene = Scene::new("overtaken");
        typed(&mut scene.tui, ":w<CR><C-c>");
        scene.disk.complete(Err(Error::Denied));
        assert_eq!(typed(&mut scene.tui, keys), Step::Quit(code));
        told(scene.finish(None), FAILED);
    }
}

const TERMINAL: &str = "tui::leave_tests::a_signal_decides_what_the_wait_tells";

#[test]
fn a_signal_decides_what_the_wait_tells() {
    if std::env::var_os(CHILD).is_some() {
        signalled();
        return;
    }
    let rig = Rig::new("leave-signals");
    let session = Session(format!("leave-signals-{}", std::process::id()));
    launch(&session, &rig.dir().join("none"), rig.dir(), TERMINAL);
    let done = rig.dir().join("done");
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !done.exists() {
        let errors = rig.dir().join("child-errors.log");
        let errors = std::fs::read_to_string(errors).unwrap_or_default();
        assert!(!errors.contains("panicked"), "{errors}");
        assert!(std::time::Instant::now() < end, "{errors}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn kill(signal: &str) {
    let pid = std::process::id().to_string();
    let sent = std::process::Command::new("kill").args([signal, &pid]).status();
    assert!(sent.unwrap().success());
}

/// The terminal is entered, so the editor's own handlers are there.
fn signalled() {
    term::enter().unwrap();
    term::leave().unwrap();
    let still = "still saving \"module/slow/file\"";
    let bare = |name: &str| {
        let scene = Scene::left(name, ":q!<CR>");
        let links = Links::listen(
            scene.rig.dir().join("s").to_str().unwrap(),
            None,
            &scene.kernel,
        );
        let links = RefCell::new(links.unwrap_or_else(|e| panic!("{e}")));
        let (disk, mut looks) = (scene.disk.clone(), 0);
        scene.each(move || {
            looks += 1;
            (looks == 40).then(|| disk.complete(Err(Error::Denied)));
            true
        });
        scene.finish(Some(&links))
    };
    kill("-INT");
    told(bare("bare-int"), FAILED);
    kill("-INT");
    told(Scene::left("remote-int", ":q!<CR>").finish(None), still);
    // Nothing after this can take the signal back.
    let remote = Scene::left("remote-term", ":q!<CR>");
    remote.each(|| !term::stopped());
    let mut saving = Scene::new("saving-term");
    typed(&mut saving.tui, ":w<CR>");
    saving.each(|| !term::stopped());
    let mut failed = Scene::new("failed-term");
    typed(&mut failed.tui, ":w<CR><C-c>");
    failed.disk.complete(Err(Error::Denied));
    failed.tui.tick().unwrap();
    let quiet = Scene::new("quiet-term");
    kill("-TERM");
    while !term::stopped() {
        std::thread::yield_now();
    }
    told(remote.finish(None), still);
    told(saving.finish(None), "link gone, not known whether ");
    told(failed.finish(None), FAILED);
    told(bare("bare-term"), FAILED);
    assert!(matches!(quiet.finish(None), Err(Fail::Signal)));
    let root = std::env::var_os(ARTIFACTS).unwrap();
    std::fs::write(std::path::Path::new(&root).join("done"), b"").unwrap();
}
