//! What a run under `/bin` holds open when an op of its own fails.
//!
//! `dmesg` and `watch` both open something before they have a cell to
//! hand it to — a handle on the log, a watch on the target — and both
//! then ask one more thing of the Kernel. The tree here answers every
//! op a run makes and refuses that last one, which a Kernel of its own
//! never does; what the run leaves open is read off the closes.

use std::cell::{Cell, RefCell};

use reovim_kernel_interface::{
    Calls, Decl, DriverId, Error, Flags, Handle, Info, Kind, Op, Out, Outcome,
    Rd, Reply, Rights, Token,
};
use reovim_module_sysutils::Sysutils;
use reovim_module_sysutils::bins::dmesg_follow::dmesg_follow;
use reovim_module_sysutils::bins::dmesg_follow::dmesg_follow::Api as Dmesg;
use reovim_module_sysutils::bins::log::log;
use reovim_module_sysutils::bins::log::log::Api as Log;
use reovim_module_sysutils::bins::watch::watch;
use reovim_module_sysutils::bins::watch::watch::Api as Watch;
use reovim_sdk::walk::ROOT;

/// A tree that answers the ops a run makes of it: every `Lookup` is
/// the rd after the one asked, an `Open` is a handle counted here, and
/// the two reads a run follows its target with answer `Denied`.
#[derive(Default)]
struct Tree {
    open: Cell<u64>,
    /// The log grows by one entry with each read of it, up to 100; the
    /// clock stands at 3.
    grows: bool,
    /// Entries the log has.
    entries: Cell<u64>,
    closed: RefCell<Vec<Handle>>,
}

impl Tree {
    /// The handles the run handed back.
    fn closed(&self) -> Vec<Handle> {
        self.closed.borrow().clone()
    }

    /// Handle 1 is the log, whose entry N came at N, and 2 the clock.
    fn read(&self, h: Handle, at: u64) -> Reply<Out> {
        if h == Handle(2) {
            let clock = b"3"[usize::from(at > 0)..].to_vec();
            return Reply::ok(Out::Bytes(clock));
        }
        let seq = self.entries.get() + 1;
        self.entries.set(seq);
        if seq > 100 {
            return Reply::err(Error::Denied);
        }
        let mut entry = Vec::new();
        entry.extend(seq.to_le_bytes());
        entry.extend(seq.to_le_bytes());
        entry.extend([0; 4]);
        entry.push(6);
        entry.extend([0; 4]);
        Reply::ok(Out::Bytes(entry))
    }
}

impl Calls for Tree {
    fn register(
        &self,
        _: DriverId,
        parent: Rd,
        _: Option<&str>,
    ) -> Result<Rd, Error> {
        Ok(Rd(parent.0 + 1))
    }

    fn name(&self, _: Rd, _: Option<&str>) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn report(&self, _: Rd, _: Flags, _: &[Decl]) -> Result<(), Error> {
        Ok(())
    }

    fn unregister(&self, _: Rd) -> Result<(), Error> {
        Ok(())
    }

    fn changed(&self, _: Rd, _: Kind) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn done(&self, _: Token, _: Outcome) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn open(&self, _: Rd, _: Rights) -> Result<Handle, Error> {
        self.open.set(self.open.get() + 1);
        Ok(Handle(self.open.get()))
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        match op {
            Op::Lookup { name, .. }
                if matches!(name.as_str(), "self" | "env") =>
            {
                Reply::err(Error::Unsupported)
            }
            Op::Lookup { rd, .. } => Reply::ok(Out::Rd(Rd(rd.0 + 1))),
            Op::Info { rd } => Reply::ok(Out::Info(named(rd))),
            Op::Watch { .. } => Reply::ok(Out::Unit),
            Op::Close { h } => {
                self.closed.borrow_mut().push(h);
                Reply::ok(Out::Unit)
            }
            Op::Read { h, at, .. } if self.grows => self.read(h, at),
            Op::Read { .. } | Op::Since { .. } => Reply::err(Error::Denied),
            _ => Reply::err(Error::Unsupported),
        }
    }
}

/// What this tree caches about `rd`, which is a name and nothing more.
fn named(rd: Rd) -> Info {
    Info {
        name: Some(format!("rd{}", rd.0)),
        flags: Flags::READ,
        ctime: 0,
        mtime: 0,
        atime: 0,
        apis: Vec::new(),
    }
}

/// A `dmesg` run with nothing asked for but the tail, which is the run
/// that keeps its handle on the log.
fn tailing() -> dmesg_follow::Request {
    dmesg_follow::Request {
        surface: "/".into(),
        args: dmesg_follow::Input {
            t: false,
            T: false,
            H: false,
            d: false,
            r: false,
            x: false,
            k: false,
            W: false,
            f: String::new(),
            l: String::new(),
        },
    }
}

#[test]
fn a_dmesg_that_cannot_read_the_log_hands_its_handle_back() {
    let tree = Tree::default();
    let run = Dmesg::value(&Sysutils::default(), &tree, ROOT, tailing());

    assert_eq!(run, Err(Error::Denied));
    let (log, time) = (Handle(1), Handle(2));
    assert_eq!(tree.closed(), [time, log]);
}

#[test]
fn a_watch_that_cannot_read_the_ring_hands_its_watch_back() {
    let tree = Tree::default();
    let args = watch::Request {
        surface: "/".into(),
        args: watch::Input { target: "note".into() },
    };
    let run = Watch::value(&Sysutils::default(), &tree, ROOT, args);

    assert_eq!(run, Err(Error::Denied));
    assert_eq!(tree.closed(), [Handle(1)], "the handle that watched");
}

#[test]
fn a_log_that_grows_with_each_read_of_it_ends_where_it_stood() {
    let tree = Tree { grows: true, ..Tree::default() };
    let args = log::Input { since: 0 };
    let request = log::Request { surface: "/".into(), args };
    let shown = Log::value(&Sysutils::default(), &tree, ROOT, request);
    let seqs: Vec<_> = shown.unwrap().iter().map(|entry| entry.seq).collect();
    assert_eq!(seqs, [1, 2, 3]);
}
