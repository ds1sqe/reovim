#![no_std]
#![forbid(unsafe_code)]
//! Markdown over a Buffer: what a `.md` draft's constructs look like,
//! served to whoever draws it; a Module a Client loads.
//!
//! It holds no region and shows nothing of its own. Its home,
//! `/self/markdown`, is a Container that answers for the name of a
//! draft under `/self/dev/buffers` whose `source` is a Markdown file:
//! the child is made when it is first asked for, with a `looks` Driver
//! under it, and any other name is `Invalid`. Nothing stands there
//! ahead of the ask, so the drawer's own walk is what makes a child
//! come, and a draft that goes takes its child with it at the next
//! ask.
//!
//! `runs` reads the draft whole and answers the looks of the lines the
//! range meets: the construct's own meaning over its text and `MARKER`
//! over the markers, which the drawer conceals. It names meanings and
//! never colours, and it edits nothing: `:w` writes the bytes it read.
//! Structural captures come from the public syntax view. Without a usable
//! Markdown grammar/query there are no decorations; no local parse runs.

extern crate alloc;

mod looks;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::{
    NONE,
    chrome::{regions, view_options},
    looks as api,
};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, ops};
use reovim_syntax_api::view;

/// The one Driver of this Module, which serves every node it has.
const ME: DriverId = DriverId(0);

/// Where the drafts a Client holds stand.
const DRAFTS: &str = "/self/dev/buffers";

/// The Plugin, ready for a Client to load.
#[must_use]
pub fn boot() -> Booted {
    let markdown = Rc::new(Loaded::default());
    Booted { module: markdown.clone(), drivers: alloc::vec![markdown] }
}

/// One draft this Plugin decorates.
struct Served {
    /// `/self/markdown/<n>`, which goes when the draft does.
    node: Rd,
    /// `/self/markdown/<n>/looks`, whose `runs` the drawer reads.
    looks: Rd,
    /// `/self/dev/buffers/<n>`, whose bytes the parse reads.
    draft: Rd,
}

/// What the Plugin keeps: the drafts it has been asked for, and
/// nothing else. No borrow of it outlives an op.
#[derive(Default)]
struct Loaded {
    served: RefCell<Vec<Served>>,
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

    /// Present the structural captures over the requested source lines.
    fn runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: api::Range,
    ) -> Result<api::Runs, Error> {
        let draft = self.draft(rd)?;
        let syntax = match ops::lookup(ctx, draft, "syntax") {
            Ok(rd) => rd,
            Err(Error::Invalid | Error::Unsupported) => {
                return Ok(api::Runs { items: Vec::new(), settled: true });
            }
            Err(error) => return Err(error),
        };
        let conceal = conceal(ctx, args.window)?;
        let bytes = ops::bytes(ctx, draft)?;
        let text = core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
        let visible = viewport(&bytes, &args)?;
        let h = ctx.open(syntax, Rights::READ)?;
        let mut calls = ctx;
        let answer = view::Call(&mut calls, h).decorations(view::Range {
            from: visible.start as u64,
            to: visible.end as u64,
        });
        let _ = ops::close(ctx, h);
        let answer = answer?;
        Ok(api::Runs {
            items: looks::looks(text, visible, &answer.items, conceal)?,
            settled: answer.settled,
        })
    }
}

impl Loaded {
    /// The child `name` stands for, registered now with its `looks`
    /// Driver under it: `Invalid` for a name that is no draft of this
    /// Client's, and for a draft whose source is no Markdown file.
    fn came(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
        let draft = ops::lookup(ctx, cell::resolve(ctx, ROOT, DRAFTS)?, name)?;
        if !ours(ctx, draft) {
            return Err(Error::Invalid);
        }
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

/// Whether the draft `draft` is one of this Plugin's: its `source` is
/// a file whose name ends as Markdown's does. A draft over nothing has
/// no source and is nobody's to decorate.
fn ours(ctx: &dyn Calls, draft: Rd) -> bool {
    let Ok(child) = ops::lookup(ctx, draft, "source") else { return false };
    let Ok(held) = ops::bytes(ctx, child) else { return false };
    let Ok(source) = decode::<Rd>(&held) else { return false };
    let Ok(info) = ops::info(ctx, source) else { return false };
    let name = info.name.unwrap_or_default();
    reovim_client_api::reference::markdown(&name)
}

/// Widen to the source lines the drawer asks to present.
fn viewport(
    bytes: &[u8],
    args: &api::Range,
) -> Result<core::ops::Range<usize>, Error> {
    let from = usize::try_from(args.from).map_err(|_| Error::Invalid)?;
    let to = usize::try_from(args.to).map_err(|_| Error::Invalid)?;
    if from > to || to > bytes.len() {
        return Err(Error::Invalid);
    }
    let start =
        bytes[..from].iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
    let end = bytes[to..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |at| to + at);
    Ok(start..end)
}

fn conceal(ctx: &dyn Calls, window: Rd) -> Result<bool, Error> {
    if window == NONE {
        return Ok(true);
    }
    let rd = match ops::lookup(ctx, window, "context") {
        Ok(rd) => rd,
        Err(Error::Invalid | Error::Unsupported) => return Ok(true),
        Err(error) => return Err(error),
    };
    let context: regions::Context = decode(&ops::bytes(ctx, rd)?)?;
    if context.options == NONE {
        return Ok(true);
    }
    let h = ctx.open(context.options, Rights::READ)?;
    let result = view_options::Call(&mut &*ctx, h).snapshot();
    ops::close(ctx, h)?;
    Ok(result?.hide_markers)
}
