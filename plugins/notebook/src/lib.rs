#![no_std]
#![forbid(unsafe_code)]
//! Discoverable notebook declarations for this Client's drafts.
//!
//! Load [`boot`] at `/self/notebook`, then resolve a draft's name there.
//! Operations are declared but currently return `Error::Unsupported`.

extern crate alloc;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::notebook;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights,
};
use reovim_sdk::{cell, ops, walk::ROOT};

/// The notebook service, ready to load at `/self/notebook`.
///
/// ```
/// let service = reovim_plugin_notebook::boot();
/// assert!(!service.drivers.is_empty());
/// ```
#[must_use]
pub fn boot() -> Booted {
    let service = Rc::new(Loaded::default());
    Booted { module: service.clone(), drivers: alloc::vec![service] }
}

struct Served {
    node: Rd,
    draft: Rd,
}

#[derive(Default)]
struct Loaded {
    served: RefCell<Vec<Served>>,
}

impl Module for Loaded {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Loaded {
    fn lookup(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Reply<Rd> {
        self.reap(ctx);
        self.came(ctx, home, name).into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != notebook::hash() {
            return Reply::err(Error::Unsupported);
        }
        notebook::dispatch(self, ctx, Rd(h), method, input).into()
    }
}

impl notebook::Api for Loaded {
    fn run(&self, _: &dyn Calls, _: Rd, _: u64) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }

    fn run_at(&self, _: &dyn Calls, _: Rd, _: u64) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }

    fn cells(&self, _: &dyn Calls, _: Rd) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }

    fn result(&self, _: &dyn Calls, _: Rd, _: u64) -> Result<Rd, Error> {
        Err(Error::Unsupported)
    }

    fn restart(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

impl Loaded {
    fn came(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
        let drafts = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let draft = ops::lookup(ctx, drafts, name)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        ctx.report(node, Flags::READ.union(Flags::WRITE), &[notebook::decl()])?;
        self.served.borrow_mut().push(Served { node, draft });
        Ok(node)
    }

    fn reap(&self, ctx: &dyn Calls) {
        let gone: Vec<Rd> = self
            .served
            .borrow()
            .iter()
            .filter(|it| ops::info(ctx, it.draft).is_err())
            .map(|it| it.node)
            .collect();
        self.served.borrow_mut().retain(|it| !gone.contains(&it.node));
        for node in gone {
            let _ = ctx.unregister(node);
        }
    }
}
