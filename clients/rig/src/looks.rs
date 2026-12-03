//! Two-provider native journeys use real declared looks Drivers.

use std::{cell::Cell, rc::Rc};

use reovim_client::Host;
use reovim_client_api::looks;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, ops, walk::ROOT};

/// Load retained marks; draft children appear on normal looks discovery.
///
/// # Errors
/// Returns the Host's module admission failure.
pub fn signs(
    host: &Host,
    name: &str,
    marks: Vec<looks::Sign>,
) -> Result<(), Error> {
    load(host, name, marks, Vec::new(), false).map(drop)
}

/// Load retained virtual items through the normal looks declaration.
///
/// # Errors
/// Returns the Host's module admission failure.
pub fn virtuals(
    host: &Host,
    name: &str,
    items: Vec<looks::Virtual>,
) -> Result<(), Error> {
    load(host, name, Vec::new(), items, false).map(drop)
}

fn load(
    host: &Host,
    name: &str,
    marks: Vec<looks::Sign>,
    items: Vec<looks::Virtual>,
    pending: bool,
) -> Result<Rc<Cell<u64>>, Error> {
    let reads = Rc::new(Cell::new(0));
    let provider =
        Rc::new(Looks { marks, items, pending, reads: reads.clone() });
    host.load(name, provider.clone(), vec![provider])?;
    Ok(reads)
}

/// Load an empty looks provider and count its actual API calls.
///
/// # Errors
/// Returns the Host's module admission failure.
pub fn counted(host: &Host, name: &str) -> Result<Rc<Cell<u64>>, Error> {
    load(host, name, Vec::new(), Vec::new(), false)
}

/// Load a looks provider awaiting decorations in every viewport.
/// For example, `pending(&host, "pending-looks")?` makes runs return Busy.
///
/// # Errors
/// Returns the Host's module admission failure.
pub fn pending(host: &Host, name: &str) -> Result<(), Error> {
    load(host, name, Vec::new(), Vec::new(), true).map(drop)
}

struct Looks {
    pending: bool,
    reads: Rc<Cell<u64>>,
    marks: Vec<looks::Sign>,
    items: Vec<looks::Virtual>,
}

impl Module for Looks {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Looks {
    fn lookup(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Reply<Rd> {
        let result = || {
            let buffers = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
            ops::lookup(ctx, buffers, name)?;
            let node = ctx.register(DriverId(0), home, Some(name))?;
            ctx.report(node, Flags::READ.union(Flags::CONTAINER), &[])?;
            let looks = ctx.register(DriverId(0), node, Some("looks"))?;
            ctx.report(looks, Flags::READ, &[looks::decl()])?;
            Ok(node)
        };
        result().into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != looks::hash() {
            return Reply::err(Error::Unsupported);
        }
        self.reads.set(self.reads.get() + 1);
        looks::dispatch(self, ctx, Rd(h), number, input).into()
    }
}

impl looks::Api for Looks {
    fn runs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<looks::Runs, Error> {
        if self.pending {
            return Err(Error::Busy);
        }
        Ok(looks::Runs { items: Vec::new(), settled: true })
    }

    fn lines(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        Ok(self.items.clone())
    }

    fn signs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Sign>, Error> {
        Ok(self.marks.clone())
    }
}
