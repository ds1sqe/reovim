//! While an editor starts, the server is asked once for each name.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use reovim_client::{Carrier, Client, Fault, Host};
use reovim_kernel_interface::wire::{self, Message};
use reovim_kernel_interface::{Error, Op, Out, Rd, Reply};
use reovim_sdk::ops;

const DIR: Rd = Rd(7);

/// The files in one directory, and what was asked about them.
#[derive(Default)]
struct Server {
    files: RefCell<BTreeMap<String, Rd>>,
    asked: Cell<u32>,
    /// The next answer is lost with its link.
    breaks: Cell<bool>,
}

struct Link {
    server: Rc<Server>,
    reply: Option<Result<Vec<u8>, Fault>>,
}

impl Carrier for Link {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let (seq, message) = wire::decode(bytes).unwrap();
        let answer = match message {
            Message::Connect { .. } => Ok(Out::Rds(vec![Rd(1), Rd(2)])),
            Message::Request(op) => self.server.request(&op)?,
            other => panic!("{other:?}"),
        };
        Ok(wire::encode(seq, &Message::Reply(Reply::Ready(answer))))
    }

    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        self.reply = Some(self.exchange(&bytes));
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        self.reply.take().transpose()
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        Ok(())
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        Ok(())
    }
}

impl Server {
    fn request(&self, op: &Op) -> Result<Result<Out, Error>, Fault> {
        self.asked.set(self.asked.get() + 1);
        let breaks = self.breaks.take();
        (!breaks).then(|| self.answer(op)).ok_or(Fault::Carrier)
    }

    fn answer(&self, op: &Op) -> Result<Out, Error> {
        match op {
            Op::Lookup { rd: DIR, name } => {
                let files = self.files.borrow();
                files.get(name).map(|rd| Out::Rd(*rd)).ok_or(Error::Invalid)
            }
            Op::Lookup { .. } => Ok(Out::Rd(Rd(5))),
            Op::Parent { .. } => Ok(Out::Rd(DIR)),
            Op::Since { cursor } => Ok(Out::Events {
                events: vec![],
                cursor: *cursor,
                serve: vec![],
            }),
            other => panic!("{other:?}"),
        }
    }

    fn puts(&self, name: &str, rd: u64) {
        self.files.borrow_mut().insert(name.into(), Rd(rd));
    }

    /// What `name` is now, and how often the server was asked for it.
    fn finds(&self, host: &Host, name: &str) -> (Result<Rd, Error>, u32) {
        let before = self.asked.get();
        let found = ops::lookup(&host.own(), DIR, name);
        (found, self.asked.get() - before)
    }
}

/// An editor that starts, over a server that holds `note`.
fn starting() -> (Host, Rc<Server>) {
    let server = Rc::new(Server::default());
    server.puts("note", 10);
    let link = Link { server: server.clone(), reply: None };
    let client =
        Client::connect(Box::new(link), b"name".to_vec(), None, || 0).unwrap();
    let host = Host::over(client, || 0);
    // With the first lookup the Host finds its own place at the server.
    assert!(ops::lookup(&host.own(), DIR, "none").is_err());
    host.ask_once();
    (host, server)
}

#[test]
fn a_name_is_asked_for_once_until_the_first_frame() {
    let (host, server) = starting();
    assert_eq!(server.finds(&host, "note"), (Ok(Rd(10)), 1));
    assert_eq!(server.finds(&host, "note"), (Ok(Rd(10)), 0));
    for asks in [1, 0] {
        let before = server.asked.get();
        assert_eq!(ops::parent(&host.own(), Rd(10)), Ok(DIR));
        assert_eq!(server.asked.get() - before, asks);
    }
    // Another file has the name now.
    server.puts("note", 11);
    host.shown();
    assert_eq!(server.finds(&host, "note"), (Ok(Rd(11)), 1));
    assert_eq!(server.finds(&host, "note"), (Ok(Rd(11)), 1));
}

#[test]
fn a_file_made_in_between_is_found() {
    let (host, server) = starting();
    assert_eq!(server.finds(&host, "new"), (Err(Error::Invalid), 1));
    server.puts("new", 12);
    assert_eq!(server.finds(&host, "new"), (Ok(Rd(12)), 1));
}

fn turns(host: &Host) {
    for _ in 0..20 {
        host.poll_owned();
    }
}

/// The link breaks under an ask that waits, or under one that does not.
#[test]
fn a_broken_link_ends_what_was_kept() {
    for waits in [true, false] {
        let (host, server) = starting();
        assert_eq!(server.finds(&host, "note").1, 1);
        server.puts("note", 11);
        server.breaks.set(true);
        if waits {
            assert_eq!(ops::parent(&host.own(), Rd(10)), Ok(DIR));
        } else {
            let op = Op::Parent { rd: Rd(10) };
            host.wire().submit_owned(op).unwrap();
            turns(&host);
        }
        assert!(!server.breaks.get(), "the link broke");
        assert_eq!(server.finds(&host, "note"), (Ok(Rd(11)), 1), "{waits}");
        assert_eq!(server.finds(&host, "note"), (Ok(Rd(11)), 1), "{waits}");
    }
}
