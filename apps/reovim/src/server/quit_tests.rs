//! The host's wait serves both editors on one thread. A named copy
//! needs further turns to reach disk, so its completion is controllable.
use std::cell::RefCell;

use super::*;
use reovim_client::{Carrier, Client, Fault, Host};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, finish_write, opened, save_state, typed};

struct Peer {
    kernel: Rc<Kernel>,
    links: Rc<RefCell<Links>>,
    id: u64,
    turn: Box<dyn FnMut()>,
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
fn forced_exit_rechecks_a_writer_that_started_during_another_reply() {
    quit("late-copy", true);
}

#[test]
fn forced_exit_finishes_the_second_writer_before_terminal_restore() {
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
    let mut restored = false;
    let leave = || {
        assert_eq!(save_state(&check).unwrap().phase, "done");
        assert_eq!(rig.disk("copy"), b"before after\n");
        restored = true;
        Ok(())
    };
    let result = crate::tui::finish_terminal(
        &owner,
        &Editor::new(),
        Some(&links),
        Ok(0),
        leave,
        &mut Vec::new(),
    );
    assert!(matches!(result, Ok(0)));
    assert!(restored);
}

fn open(host: &Rc<Host>, rig: &Rig, file: Option<&str>) -> Tui {
    let service = reovim_plugin_fipe::boot();
    host.load("fipe", service.module, service.drivers).unwrap();
    let editor = Editor::new();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui = opened(host, table, rig.clipping(), "", file, None).unwrap();
    tui.frame(80, 24).unwrap();
    // Drain the connection's initial lookup of self before observing
    // requests from the quitting host.
    served(host);
    tui
}

fn served(host: &Host) -> bool {
    host.wire().since().unwrap();
    host.serve() != 0
}

fn start_copy(tui: &mut Tui, host: &Host) {
    typed(tui, ":w copy<CR>");
    assert_eq!(save_state(host).unwrap().phase, "running");
}
