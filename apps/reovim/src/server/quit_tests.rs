//! The host's wait serves both editors on one thread. A named copy
//! needs further turns to reach disk, so its completion is controllable.
use std::cell::RefCell;

use super::*;
use reovim_client::{Carrier, Client, Fault, Host};
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, finish_write, opened, save_state, typed};

pub(super) struct Peer {
    pub kernel: Rc<Kernel>,
    pub links: Rc<RefCell<Links>>,
    pub id: u64,
    pub turn: Box<dyn FnMut()>,
}

impl Carrier for Peer {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (answer, reply) = sync_channel(1);
        self.links.borrow_mut().request(&self.kernel, self.id, bytes, &answer);
        let Answer::Send(Some(bytes)) = reply.try_recv().unwrap() else {
            panic!("lost peer");
        };
        Ok(bytes)
    }

    fn pause(&mut self) {
        (self.turn)();
    }
}

#[test]
fn ordinary_exit_rechecks_a_writer_that_started_during_another_reply() {
    quit("late-copy", true);
}

#[test]
fn ordinary_exit_finishes_the_second_writer_before_terminal_restore() {
    quit("second-copy", false);
}

fn quit(name: &str, late: bool) {
    let rig = Rig::new(name);
    rig.file("file", b"before\n");
    let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(2, &kernel);
    let links = Rc::new(RefCell::new(links));
    let host = |id, credential: &[u8], turn: Box<dyn FnMut()>| {
        let peer =
            Peer { kernel: kernel.clone(), links: links.clone(), id, turn };
        let client = Client::connect(
            Box::new(peer),
            credential.to_vec(),
            None,
            clock::now,
        )
        .unwrap();
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"))
    };
    let writer = host(if late { 1 } else { 2 }, b"tui:b", Box::new(|| {}));
    let other = host(if late { 2 } else { 1 }, b"tui:c", Box::new(|| {}));
    let mut tui = open(&writer, &rig, Some("file"));
    let _idle = open(&other, &rig, None);
    typed(&mut tui, "A after<Esc>");
    let mut waiting = late;
    if !waiting {
        start_copy(&mut tui, &writer);
    }
    let check = writer.clone();
    let turn = move || {
        if served(&writer) && !waiting {
            finish_write(&writer, &mut tui);
        }
        if served(&other) && waiting {
            // B answered idle. E is waiting for C and has not resumed.
            start_copy(&mut tui, &writer);
            waiting = false;
        }
    };
    let owner = host(0, b"", Box::new(turn));
    let editor = Editor::new();
    let mut main = opened_editor(&owner, &rig, None, &editor);
    assert_eq!(typed(&mut main, ":qa<CR>"), Step::Quit(0));
    let mut restored = false;
    let leave = || {
        assert_eq!(save_state(&check).unwrap().phase, "done");
        assert_eq!(rig.disk("copy"), b"before after\n");
        restored = true;
        Ok(())
    };
    let result = crate::tui::finish_terminal(
        &owner,
        &editor,
        Some((&*links, &*kernel)),
        Ok(0),
        leave,
        &mut Vec::new(),
    );
    assert!(matches!(result, Ok(0)));
    assert!(restored);
}

fn open(host: &Rc<Host>, rig: &Rig, file: Option<&str>) -> Tui {
    opened_editor(host, rig, file, &Editor::new())
}

pub(super) fn opened_editor(
    host: &Rc<Host>,
    rig: &Rig,
    file: Option<&str>,
    editor: &Rc<Editor>,
) -> Tui {
    let service = reovim_plugin_fipe::boot();
    host.load("fipe", service.module, service.drivers).unwrap();
    let editor = editor.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui = opened(host, table, rig.clipping(), "", file, None).unwrap();
    tui.frame(80, 24).unwrap();
    // Drain the connection's initial lookup of self before observing
    // requests from the quitting host.
    served(host);
    tui
}

#[test]
fn a_forced_host_quit_never_asks_a_stopped_editor_for_its_state() {
    for (keys, code) in
        [(":qa!<CR>", 0), (":cq<CR>", 1), ("ZQ", 0), (":q!<CR>", 0)]
    {
        quit_with_stopped_peer(keys, code);
    }
}

fn quit_with_stopped_peer(keys: &str, code: u8) {
    let rig = Rig::new("quiet-peer");
    rig.file("file", b"before\n");
    let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(2, &kernel);
    let links = Rc::new(RefCell::new(links));
    let attach = |id, credential: &[u8]| {
        let peer = Peer {
            kernel: kernel.clone(),
            links: links.clone(),
            id,
            turn: Box::new(|| panic!("waiting for a stopped editor")),
        };
        let client = Client::connect(
            Box::new(peer),
            credential.to_vec(),
            None,
            clock::now,
        )
        .unwrap();
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"))
    };
    let owner = attach(0, b"");
    let editor = Editor::new();
    let mut main = opened_editor(&owner, &rig, None, &editor);
    let writer = attach(1, b"tui:stopped");
    let mut peer = open(&writer, &rig, Some("file"));
    start_copy(&mut peer, &writer);
    assert_eq!(typed(&mut main, keys), Step::Quit(code));
    let mut restored = false;
    let result = crate::tui::finish_terminal(
        &owner,
        &editor,
        Some((&*links, &*kernel)),
        Ok(code),
        || {
            restored = true;
            Ok(())
        },
        &mut Vec::new(),
    );
    assert!(matches!(result, Ok(exit) if exit == code));
    assert!(restored);
    links.borrow_mut().ended(&kernel, 1);
    assert!(!rig.dir().join("copy").exists());
    assert_eq!(rig.disk("file"), b"before\n");
}

fn served(host: &Host) -> bool {
    host.wire().since().unwrap();
    host.serve() != 0
}

fn start_copy(tui: &mut Tui, host: &Host) {
    typed(tui, ":w copy<CR>");
    assert_eq!(save_state(host).unwrap().phase, "running");
}

#[test]
fn ending_a_named_link_discards_its_unsealed_copy() {
    let rig = Rig::new("interrupted-copy");
    rig.file("file", b"before\n");
    let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(2, &kernel);
    let links = Rc::new(RefCell::new(links));
    let attach = |id| {
        let peer = Peer {
            kernel: kernel.clone(),
            links: links.clone(),
            id,
            turn: Box::new(|| {}),
        };
        let client = Client::connect(
            Box::new(peer),
            format!("tui:{id}").into_bytes(),
            None,
            clock::now,
        )
        .unwrap();
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"))
    };
    let first = attach(1);
    let mut tui = open(&first, &rig, Some("file"));
    start_copy(&mut tui, &first);
    links.borrow_mut().ended(&kernel, 1);
    assert!(!rig.dir().join("copy").exists());
    let next = attach(2);
    let mut tui = open(&next, &rig, Some("file"));
    typed(&mut tui, ":w copy<CR>");
    finish_write(&next, &mut tui);
    assert_eq!(save_state(&next).unwrap().phase, "done");
    assert_eq!(rig.disk("copy"), b"before\n");
    assert_eq!(rig.disk("file"), b"before\n");
}

struct ReturningPeer {
    peer: Peer,
    writes: Rc<RefCell<Vec<u64>>>,
}

impl Carrier for ReturningPeer {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let peer = &mut self.peer;
        if !peer.links.borrow().connections.contains_key(&peer.id)
            && !editor_connection(bytes)
        {
            return Err(Fault::Carrier);
        }
        if starts_save(bytes) {
            self.writes.borrow_mut().push(peer.id);
        }
        peer.exchange(bytes)
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.peer.id += 1;
        Ok(())
    }
}

#[test]
fn reconnect_reports_an_interrupted_copy_and_keeps_the_draft() {
    let rig = Rig::new("returning-copy");
    rig.file("file", b"before\n");
    let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(2, &kernel);
    let links = Rc::new(RefCell::new(links));
    let peer = Peer {
        kernel: kernel.clone(),
        links: links.clone(),
        id: 1,
        turn: Box::new(|| {}),
    };
    let writes = Rc::new(RefCell::new(Vec::new()));
    let peer = ReturningPeer { peer, writes: writes.clone() };
    let client =
        Client::connect(Box::new(peer), b"tui:b".to_vec(), None, clock::now)
            .unwrap();
    let host =
        crate::client::over(client).unwrap_or_else(|error| panic!("{error}"));
    let mut tui = open(&host, &rig, Some("file"));
    typed(&mut tui, "A after<Esc>");
    start_copy(&mut tui, &host);
    links.borrow_mut().ended(&kernel, 1);
    finish_write(&host, &mut tui);
    assert_eq!(save_state(&host).unwrap().phase, "failed");
    assert_eq!(
        reovim_rig::said(&mut tui),
        "E212: Can't open file for writing: Link lost, copy not written"
    );
    assert!(reovim_rig::status(&mut tui).contains("[+]"));
    assert!(!rig.dir().join("copy").exists());
    assert_eq!(rig.disk("file"), b"before\n");
    assert_eq!(*writes.borrow(), [1]);
    start_copy(&mut tui, &host);
    finish_write(&host, &mut tui);
    assert_eq!(save_state(&host).unwrap().phase, "done");
    assert_eq!(rig.disk("copy"), b"before after\n");
    assert_eq!(rig.disk("file"), b"before\n");
    assert_eq!(*writes.borrow(), [1, 2]);
}

/// A link whose requests are sent without waiting, to a server that may
/// have stopped answering.
struct Queued {
    peer: Peer,
    reply: Option<Vec<u8>>,
    stopped: bool,
}

impl Carrier for Queued {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.peer.exchange(bytes)
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        if !self.stopped {
            self.reply = Some(self.peer.exchange(&bytes)?);
        }
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        Ok(self.reply.take())
    }
}

#[test]
fn an_editor_that_quits_is_not_listed_and_a_dropped_one_is() {
    for quits in [true, false] {
        let rig = Rig::new("leaves");
        let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
            .unwrap_or_else(|error| panic!("{error}"));
        let (_sender, links) = super::tests::mailbox(1, &kernel);
        let links = Rc::new(RefCell::new(links));
        let peer = Peer {
            kernel: kernel.clone(),
            links: links.clone(),
            id: 1,
            turn: Box::new(|| {}),
        };
        let client = Client::connect(
            Box::new(Queued { peer, reply: None, stopped: false }),
            b"tui:b".to_vec(),
            None,
            clock::now,
        )
        .unwrap();
        let (session, at) = (client.session(), client.cid());
        let host = crate::client::over(client)
            .unwrap_or_else(|error| panic!("{error}"));
        let editor = Editor::new();
        let _tui = opened_editor(&host, &rig, None, &editor);
        if quits {
            finished(&host, &editor);
        }
        links.borrow_mut().ended(&kernel, 1);
        let mut shell = crate::local::Local::client(&kernel, None).unwrap();
        assert_eq!(shell.info(at).is_err(), quits);
        assert_eq!(shell.info(session).is_err(), quits);
        if !quits {
            let role = shell.lookup(at, "role").unwrap();
            assert_eq!(shell.read_all(role).unwrap(), b"tui");
        }
    }
}

fn finished(host: &Host, editor: &Editor) {
    let result = crate::tui::finish_terminal(
        host,
        editor,
        None,
        Ok(0),
        || Ok(()),
        &mut Vec::new(),
    );
    assert!(matches!(result, Ok(0)));
}

#[test]
fn a_quit_leaves_a_server_that_does_not_answer() {
    let rig = Rig::new("leaves-stopped");
    let (kernel, _modules) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let (_sender, links) = super::tests::mailbox(1, &kernel);
    let links = Rc::new(RefCell::new(links));
    let peer = Peer { kernel, links, id: 1, turn: Box::new(|| {}) };
    let client = Client::connect(
        Box::new(Queued { peer, reply: None, stopped: true }),
        b"tui:b".to_vec(),
        None,
        clock::now,
    )
    .unwrap();
    let host = Host::over(client, clock::monotonic);
    let begun = Instant::now();
    finished(&host, &Editor::new());
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn each_call_that_starts_a_save_is_watched_by_a_forced_quit() {
    use reovim_kernel_interface::wire::{self, Message};
    use reovim_kernel_interface::{Handle, Hash};
    use reovim_sdk::store;
    use reovim_text_api::{open, publish, write_guard};
    let call = |api: Hash| {
        let op = Op::Call { h: Handle(1), api, method: 0, input: Vec::new() };
        starts_save(&wire::encode(1, &Message::Request(op)))
    };
    for api in [
        publish::hash(),
        write_guard::hash(),
        store::hash(),
        store::staging::hash(),
        store::guarded::hash(),
        reovim_fs_api::creation::hash(),
        reovim_fs_api::copy::hash(),
    ] {
        assert!(call(api), "{api:?}");
    }
    assert!(!call(open::hash()));
}
