//! Close submission failures cannot silently retain a newly opened reader.

use super::*;
use core::cell::RefCell;
use reovim_kernel_interface::{
    Decl, DriverId, Flags, Kind, Op, Out, Outcome, Reply, Token,
};
use reovim_sdk::encode;

const AFF: &[u8] = b"SET UTF-8\n";
const BAD_DIC: &[u8] = b"\xff";

#[derive(Clone, Copy)]
enum Fault {
    Issuer,
    Both,
    Dictionary,
}

struct Stub {
    fault: Fault,
    opens: RefCell<Vec<Rd>>,
    closes: RefCell<Vec<Handle>>,
}

impl Stub {
    fn new(fault: Fault) -> Self {
        Self { fault, opens: RefCell::default(), closes: RefCell::default() }
    }

    fn close(&self, h: Handle) -> Reply<Out> {
        self.closes.borrow_mut().push(h);
        let busy = matches!(
            (self.fault, h.0),
            (Fault::Issuer | Fault::Both, 11) | (Fault::Dictionary, 22)
        );
        if busy {
            return Reply::err(Error::Busy);
        }
        if matches!((self.fault, h.0), (Fault::Both, 21)) {
            return Reply::err(Error::Closed);
        }
        Reply::ok(Out::Unit)
    }

    fn read(h: Handle, at: u64, len: u32) -> Reply<Out> {
        let bytes = match h.0 {
            21 => AFF,
            22 => BAD_DIC,
            _ => unreachable!(),
        };
        if at == bytes.len() as u64 && len == 0 {
            return Reply::ok(Out::Bytes(Vec::new()));
        }
        assert_eq!(at, 0);
        assert_eq!(len as usize, bytes.len());
        Reply::ok(Out::Bytes(bytes.to_vec()))
    }

    fn called(
        h: Handle,
        api: reovim_kernel_interface::Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Out> {
        assert_eq!(api, source2::hash());
        assert_eq!(method, 0);
        assert_eq!(input, &[] as &[u8]);
        let (over, length) = match h.0 {
            11 => (Rd(101), AFF.len() as u64),
            12 => (Rd(102), BAD_DIC.len() as u64),
            _ => unreachable!(),
        };
        let lease = source2::Lease { over, length };
        Reply::ok(Out::Bytes(encode(&lease)))
    }
}

impl Calls for Stub {
    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
        assert_eq!(rights, Rights::READ);
        self.opens.borrow_mut().push(rd);
        let cookie = match rd.0 {
            1 => 11,
            2 => 12,
            101 => 21,
            102 => 22,
            _ => unreachable!(),
        };
        Ok(Handle(cookie))
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        if let Op::Call { h, api, method, input } = &op {
            return Self::called(*h, *api, *method, input);
        }
        if let Op::Close { h } = &op {
            return self.close(*h);
        }
        if let Op::Read { h, at, len } = &op {
            return Self::read(*h, *at, *len);
        }
        unreachable!()
    }

    fn register(
        &self,
        _: DriverId,
        _: Rd,
        _: Option<&str>,
    ) -> Result<Rd, Error> {
        unreachable!()
    }
    fn name(&self, _: Rd, _: Option<&str>) -> Result<(), Error> {
        unreachable!()
    }
    fn report(&self, _: Rd, _: Flags, _: &[Decl]) -> Result<(), Error> {
        unreachable!()
    }
    fn unregister(&self, _: Rd) -> Result<(), Error> {
        unreachable!()
    }
    fn changed(&self, _: Rd, _: Kind) -> Result<(), Error> {
        unreachable!()
    }
    fn done(&self, _: Token, _: Outcome) -> Result<(), Error> {
        unreachable!()
    }
}

#[test]
fn failed_issuer_close_attempts_the_new_reader_close() {
    let ctx = Stub::new(Fault::Issuer);
    assert!(matches!(Input::open(&ctx, Rd(1), 64), Err(Error::Busy)));
    assert_eq!(*ctx.opens.borrow(), [Rd(1), Rd(101)]);
    assert_eq!(*ctx.closes.borrow(), [Handle(11), Handle(21)]);
}

#[test]
fn both_close_refusals_report_reader_cleanup_error() {
    let ctx = Stub::new(Fault::Both);
    assert!(matches!(Input::open(&ctx, Rd(1), 64), Err(Error::Closed)));
    assert_eq!(*ctx.opens.borrow(), [Rd(1), Rd(101)]);
    assert_eq!(*ctx.closes.borrow(), [Handle(11), Handle(21)]);
}

#[test]
fn dictionary_close_failure_still_attempts_affix_close() {
    let ctx = Stub::new(Fault::Dictionary);
    assert!(matches!(
        crate::Spell::parsed(&ctx, Rd(1), Rd(2)),
        Err(Error::Busy)
    ));
    assert_eq!(*ctx.opens.borrow(), [Rd(1), Rd(101), Rd(2), Rd(102)]);
    assert_eq!(
        *ctx.closes.borrow(),
        [Handle(11), Handle(12), Handle(22), Handle(21)]
    );
}
