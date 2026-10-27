//! Select real eager text for the retained-snapshot credit oracle only.

use super::{Calls, Cell, Error, Handle, Hash, Rc, Rd, Reply, Server, ops};
use reovim_kernel_interface::{Driver, DriverId, Flags, Kind, Module};
use reovim_sdk::store;

struct Eager {
    source: Rd,
    rd: Cell<Option<Rd>>,
    modified: Cell<u64>,
}

pub fn at(server: &Server, source: Rd) -> Rd {
    let it =
        Rc::new(Eager { source, rd: Cell::new(None), modified: Cell::new(0) });
    server.kernel.load("eager-credit", it.clone(), vec![it.clone()]).unwrap();
    it.rd.get().unwrap()
}

impl Eager {
    fn observed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let modified = ops::info(ctx, self.source)?.mtime;
        if self.modified.replace(modified) != modified {
            ctx.changed(self.rd.get().ok_or(Error::Gone)?, Kind::Modify)?;
        }
        Ok(())
    }
}

impl Module for Eager {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("large.bin"))?;
        ctx.report(
            rd,
            Flags::READ | Flags::WRITE,
            &[store::decl(), store::staging::decl()],
        )?;
        self.rd.set(Some(rd));
        self.modified.set(ops::info(ctx, self.source)?.mtime);
        Ok(())
    }
}

impl Driver for Eager {
    fn open(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        rights: reovim_kernel_interface::Rights,
    ) -> Reply<u64> {
        ctx.open(self.source, rights).map(|h| h.0).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let bytes = ops::read(ctx, Handle(h), at, u32::try_from(len).unwrap());
        bytes
            .and_then(|bytes| {
                self.observed(ctx)?;
                Ok(bytes)
            })
            .into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
        let written = ops::write(ctx, Handle(h), at, bytes.to_vec());
        written
            .and_then(|written| {
                self.observed(ctx)?;
                usize::try_from(written).map_err(|_| Error::NoSpace)
            })
            .into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        _h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let declaration = if api == store::hash() {
            store::decl()
        } else {
            store::staging::decl()
        };
        let method = declaration.method(method).ok_or(Error::Invalid);
        method
            .and_then(|method| {
                ops::call(ctx, self.source, api, method, input.to_vec())
            })
            .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        ops::close(ctx, Handle(h)).into()
    }
}
