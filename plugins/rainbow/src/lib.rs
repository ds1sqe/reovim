#![no_std]
#![forbid(unsafe_code)]
//! Grammar-marked bracket depth over unchanged Buffer bytes.
//!
//! ```
//! let _plugin = reovim_plugin_rainbow::boot();
//! ```

extern crate alloc;
#[cfg(test)]
extern crate std;

mod paint;
mod seed;
mod stack;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::looks as api;
use reovim_client_api::windows::windows;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, ops};

/// The one Driver of this Module, which serves every node it has.
const ME: DriverId = DriverId(0);

/// Where the drafts a Client holds stand.
const DRAFTS: &str = "/self/dev/buffers";

/// The Plugin, ready for a Client to load.
///
/// ```
/// let _plugin = reovim_plugin_rainbow::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let rainbow = Rc::new(Loaded::default());
    Booted { module: rainbow.clone(), drivers: alloc::vec![rainbow] }
}

/// One draft this Plugin decorates.
struct Served {
    /// `/self/rainbow/<n>`, which goes when the draft does.
    node: Rd,
    /// `/self/rainbow/<n>/looks`, whose `runs` the drawer reads.
    looks: Rd,
    /// The draft whose syntax facts and bracket bytes the Plugin reads.
    draft: Rd,
}

/// Draft bindings and bounded window presentations. No borrow outlives
/// an operation into another provider.
#[derive(Default)]
struct Loaded {
    served: RefCell<Vec<Served>>,
    cache: RefCell<alloc::collections::BTreeMap<Rd, paint::State>>,
}

impl Module for Loaded {
    /// Nothing: the home stands empty until somebody asks it for a
    /// draft, and the tree says which drafts there are.
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Loaded {
    /// The home, asked for a name: the drafts that went are let go
    /// first, then the one asked for is made where it is ours.
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            return Reply::err(Error::Unsupported);
        }
        self.reap(ctx);
        self.came(ctx, rd, name).into()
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
        if api != api::hash() {
            return Reply::err(Error::Unsupported);
        }
        api::dispatch(self, ctx, Rd(h), method, input).into()
    }
}

impl api::Api for Loaded {
    fn signs(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: api::Range,
    ) -> Result<Vec<api::Sign>, Error> {
        Err(Error::Unsupported)
    }

    fn lines(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: api::Range,
    ) -> Result<Vec<api::Virtual>, Error> {
        Err(Error::Unsupported)
    }

    fn runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: api::Range,
    ) -> Result<api::Runs, Error> {
        if args.window == reovim_client_api::NONE {
            return Ok(api::Runs { items: Vec::new(), settled: true });
        }
        let draft = self.draft(rd)?;
        let facts = match window_facts(ctx, args.window) {
            Ok(facts) => facts,
            Err(Error::Busy | Error::Stale) => {
                // Row motion also collects runs before facts can commit.
                return Ok(api::Runs { items: Vec::new(), settled: false });
            }
            Err(error) => return Err(error),
        };
        if facts.over != draft {
            return Ok(api::Runs { items: Vec::new(), settled: false });
        }
        self.cache
            .borrow_mut()
            .retain(|window, _| ops::info(ctx, *window).is_ok());
        let mut state =
            self.cache.borrow_mut().remove(&args.window).unwrap_or_default();
        let answer = state.read(ctx, facts, &args);
        self.cache.borrow_mut().insert(args.window, state);
        answer
    }
}

impl Loaded {
    /// The child `name` stands for, registered now with its `looks`
    /// Driver under it: `Invalid` for a name that is no draft of this
    /// Client's, and for a draft outside the Client buffers.
    fn came(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
        let draft = ops::lookup(ctx, cell::resolve(ctx, ROOT, DRAFTS)?, name)?;
        let node = ctx.register(ME, home, Some(name))?;
        ctx.report(node, Flags::READ.union(Flags::CONTAINER), &[])?;
        let looks = ctx.register(ME, node, Some("looks"))?;
        ctx.report(looks, Flags::READ, &[api::decl()])?;
        self.served.borrow_mut().push(Served { node, looks, draft });
        Ok(node)
    }

    /// The drafts that are no longer there, let go with their children:
    /// what the tree has retired this Plugin holds no node for.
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

    /// The draft the `looks` node `rd` stands over.
    fn draft(&self, rd: Rd) -> Result<Rd, Error> {
        let served = self.served.borrow();
        let found = served.iter().find(|it| it.looks == rd);
        found.map(|it| it.draft).ok_or(Error::Invalid)
    }
}

fn window_facts(ctx: &dyn Calls, window: Rd) -> Result<windows::Facts, Error> {
    let rd = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
    let h = ctx.open(rd, Rights::READ)?;
    let result = windows::Call(&mut &*ctx, h).facts(window);
    ops::close(ctx, h)?;
    result.map_err(
        |error| {
            if error == Error::Stale { Error::Busy } else { error }
        },
    )
}
