//! The private lease must precede READ publication and roll back safely.

extern crate std;

use super::*;
use crate::Node;
use core::cell::{Cell, RefCell};
use reovim_kernel_interface::{
    Decl, Driver, Handle, Kind, Op, Out, Outcome, Reply, Token,
};
use std::path::PathBuf;

struct File(PathBuf);

impl Drop for File {
    fn drop(&mut self) {
        if std::thread::panicking() {
            std::eprintln!("retained source fixture: {}", self.0.display());
            return;
        }
        let _ = std::fs::remove_file(&self.0);
    }
}

fn file(name: &str) -> (File, Fs, Rd, u64) {
    let path = std::env::temp_dir().join(alloc::format!(
        "reovim-fs-source2-{name}-{}",
        std::process::id()
    ));
    std::fs::write(&path, b"data").unwrap();
    let fs = Fs::new(path.to_str().unwrap().into());
    let rd = Rd(7);
    fs.nodes.borrow_mut().insert(
        rd,
        Node {
            path: path.to_str().unwrap().into(),
            dir: false,
            seen: None,
            version: 0,
        },
    );
    fs.sources.borrow_mut().home = Some(Rd(8));
    let issuer = fs.sources.borrow_mut().open(rd, Rights::READ).unwrap();
    (File(path), fs, rd, issuer)
}

#[derive(Clone, Copy)]
enum Phase {
    RejectReport,
    EndIssuer,
    Publish,
}

struct Boundary<'a> {
    fs: &'a Fs,
    issuer: u64,
    phase: Phase,
    next: Cell<u64>,
    registered: RefCell<Vec<Rd>>,
    unregistered: RefCell<Vec<Rd>>,
}

impl Boundary<'_> {
    fn new(fs: &Fs, issuer: u64, phase: Phase) -> Boundary<'_> {
        Boundary {
            fs,
            issuer,
            phase,
            next: Cell::new(100),
            registered: RefCell::default(),
            unregistered: RefCell::default(),
        }
    }
}

impl Calls for Boundary<'_> {
    fn register(
        &self,
        _: DriverId,
        _: Rd,
        _: Option<&str>,
    ) -> Result<Rd, Error> {
        if matches!(self.phase, Phase::EndIssuer) {
            let closed = self.fs.sources.borrow_mut().close(self.issuer)?;
            assert_eq!(closed.unused, Vec::<Rd>::new());
        }
        let rd = Rd(self.next.get());
        self.next.set(rd.0 + 1);
        self.registered.borrow_mut().push(rd);
        Ok(rd)
    }

    fn report(&self, rd: Rd, flags: Flags, _: &[Decl]) -> Result<(), Error> {
        assert!(!matches!(self.phase, Phase::EndIssuer));
        assert_eq!(flags, Flags::READ);
        let bytes = self.fs.sources.borrow_mut().read(rd, 0, 4);
        assert_eq!(bytes.unwrap().unwrap().as_slice(), b"data");
        match self.phase {
            Phase::RejectReport => Err(Error::Busy),
            Phase::Publish => Ok(()),
            Phase::EndIssuer => unreachable!(),
        }
    }

    fn unregister(&self, rd: Rd) -> Result<(), Error> {
        assert!(self.fs.sources.borrow_mut().read(rd, 0, 4).is_none());
        self.unregistered.borrow_mut().push(rd);
        Ok(())
    }

    fn name(&self, _: Rd, _: Option<&str>) -> Result<(), Error> {
        unreachable!()
    }
    fn changed(&self, _: Rd, _: Kind) -> Result<(), Error> {
        unreachable!()
    }
    fn done(&self, _: Token, _: Outcome) -> Result<(), Error> {
        unreachable!()
    }
    fn open(&self, _: Rd, _: Rights) -> Result<Handle, Error> {
        unreachable!()
    }
    fn submit(&self, _: Op) -> Reply<Out> {
        unreachable!()
    }
}

#[test]
fn report_sees_native_lease_then_refusal_rolls_back_each_over() {
    let (_file, fs, rd, issuer) = file("report");
    let ctx = Boundary::new(&fs, issuer, Phase::RejectReport);
    for _ in 0..=MAX_LEASES {
        assert!(matches!(fs.lease2(&ctx, issuer, rd), Err(Error::Busy)));
        let over = *ctx.registered.borrow().last().unwrap();
        assert!(fs.sources.borrow_mut().read(over, 0, 4).is_none());
        assert_eq!(ctx.unregistered.borrow().last(), Some(&over));
    }
    assert_eq!(*ctx.registered.borrow(), *ctx.unregistered.borrow());
}

#[test]
fn issuer_closed_during_register_cannot_publish_a_lease() {
    let (_file, fs, rd, issuer) = file("issuer");
    let ctx = Boundary::new(&fs, issuer, Phase::EndIssuer);
    assert!(matches!(fs.lease2(&ctx, issuer, rd), Err(Error::Closed)));
    let over = ctx.registered.borrow()[0];
    assert!(fs.sources.borrow_mut().read(over, 0, 4).is_none());
    assert_eq!(ctx.unregistered.borrow().as_slice(), &[over]);
}

#[test]
fn failed_reader_cookie_allocation_keeps_issuer_ownership() {
    let (_file, fs, rd, issuer) = file("cookie-overflow");
    let ctx = Boundary::new(&fs, issuer, Phase::Publish);
    let lease = fs.lease2(&ctx, issuer, rd).unwrap();
    fs.sources.borrow_mut().cookie = u64::MAX;
    assert!(matches!(
        Driver::open(&fs, &ctx, lease.over, Rights::READ),
        Reply::Ready(Err(Error::NoSpace))
    ));
    assert!(matches!(Driver::close(&fs, &ctx, issuer), Reply::Ready(Ok(()))));
    assert_eq!(ctx.unregistered.borrow().as_slice(), &[lease.over]);
}
