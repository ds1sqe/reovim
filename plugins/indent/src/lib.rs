#![no_std]
#![forbid(unsafe_code)]
//! Bounded, window-local indent guides over unchanged Buffer bytes.
//!
//! ```
//! let _plugin = reovim_plugin_indent::boot();
//! ```

extern crate alloc;

mod guides;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::looks as api;
use reovim_client_api::windows::windows;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd,
    Reply, Rights,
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
/// let _plugin = reovim_plugin_indent::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let indent = Rc::new(Loaded::default());
    Booted { module: indent.clone(), drivers: alloc::vec![indent] }
}

/// One draft this Plugin decorates.
struct Served {
    /// `/self/indent/<n>`, which goes when the draft does.
    node: Rd,
    /// `/self/indent/<n>/looks`, whose `runs` the drawer reads.
    looks: Rd,
    /// `/self/dev/buffers/<n>`, whose unchanged whitespace the Plugin reads.
    draft: Rd,
}

/// Draft bindings and bounded window presentations. No borrow outlives
/// an operation into another provider.
#[derive(Default)]
struct Loaded {
    served: RefCell<Vec<Served>>,
    cache: RefCell<alloc::collections::BTreeMap<Rd, guides::Presentation>>,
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
        ctx: &dyn Calls,
        rd: Rd,
        args: api::Range,
    ) -> Result<Vec<api::Virtual>, Error> {
        if args.window == reovim_client_api::NONE {
            return Ok(Vec::new());
        }
        let draft = self.draft(rd)?;
        let facts = window_facts(ctx, args.window)?;
        if facts.over != draft {
            return Err(Error::Stale);
        }
        self.cache
            .borrow_mut()
            .retain(|window, _| ops::info(ctx, *window).is_ok());
        let cached = self
            .cache
            .borrow()
            .get(&args.window)
            .filter(|cached| cached.facts == facts && cached.settled)
            .cloned();
        let presentation =
            cached.unwrap_or_else(|| guides::present(ctx, facts));
        self.remember(ctx, rd, args.window, presentation, &args)
    }

    fn runs(
        &self,
        _: &dyn Calls,
        rd: Rd,
        args: api::Range,
    ) -> Result<api::Runs, Error> {
        let draft = self.draft(rd)?;
        let settled =
            self.cache.borrow().get(&args.window).is_none_or(|cached| {
                cached.facts.over != draft || cached.settled
            });
        Ok(api::Runs { items: Vec::new(), settled })
    }
}

impl Loaded {
    fn remember(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        window: Rd,
        presentation: guides::Presentation,
        range: &api::Range,
    ) -> Result<Vec<api::Virtual>, Error> {
        let notify = !presentation.settled
            && self
                .cache
                .borrow()
                .get(&window)
                .is_none_or(|cached| cached.settled);
        let result = match presentation.fault {
            Some(error) => Err(error),
            None => Ok(presentation
                .items
                .iter()
                .filter(|item| (range.from..=range.to).contains(&item.at))
                .cloned()
                .collect()),
        };
        self.cache.borrow_mut().insert(window, presentation);
        if notify {
            ctx.changed(rd, Kind::Modify)?;
        }
        result
    }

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
    result
}

#[cfg(test)]
mod tests;
