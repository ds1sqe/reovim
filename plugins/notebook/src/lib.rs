#![no_std]
#![forbid(unsafe_code)]
//! Cell execution and retained results for this Client's drafts.
//!
//! Load [`boot`] at `/self/notebook`, then resolve a draft's name there.
//! Calls use public Buffer operations and the draft's exec surface.

extern crate alloc;

mod source;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::{exec, notebook};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights,
};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

use source::Source;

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
    runs: BTreeMap<u64, notebook::Run>,
    replies: Vec<Rd>,
}

#[derive(Default)]
struct Loaded {
    served: RefCell<Vec<Served>>,
    replies: cell::Cells,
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
        self.reap(ctx);
        if api != notebook::hash() {
            return Reply::err(Error::Unsupported);
        }
        notebook::dispatch(self, ctx, Rd(h), method, input).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.replies.read(ctx, Rd(h), at, len).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        for served in self.served.borrow_mut().iter_mut() {
            served.replies.retain(|rd| *rd != Rd(h));
        }
        self.replies.close(ctx, Rd(h)).into()
    }
}

impl notebook::Api for Loaded {
    fn run(&self, ctx: &dyn Calls, rd: Rd, cell: u64) -> Result<Rd, Error> {
        let draft = self.draft(rd)?;
        let source = Source::read(ctx, draft)?;
        self.execute(ctx, rd, draft, &source, cell)
    }

    fn run_at(&self, ctx: &dyn Calls, rd: Rd, byte: u64) -> Result<Rd, Error> {
        let draft = self.draft(rd)?;
        let source = Source::read(ctx, draft)?;
        let cell = source.at(byte)? as u64;
        self.execute(ctx, rd, draft, &source, cell)
    }

    fn cells(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        let runs = self
            .served
            .borrow()
            .iter()
            .find(|it| it.node == rd)
            .ok_or(Error::Invalid)?
            .runs
            .values()
            .map(|run| notebook::Ran {
                cell: run.cell,
                from: run.from,
                to: run.to,
                generation: run.generation,
                tier: run.result.tier,
            })
            .collect();
        self.reply(ctx, rd, encode(&notebook::Cells { runs }))
    }

    fn result(&self, ctx: &dyn Calls, rd: Rd, cell: u64) -> Result<Rd, Error> {
        let bytes = {
            let served = self.served.borrow();
            let held =
                served.iter().find(|it| it.node == rd).ok_or(Error::Invalid)?;
            encode(held.runs.get(&cell).ok_or(Error::Invalid)?)
        };
        self.reply(ctx, rd, bytes)
    }

    fn restart(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let surface = ops::where_is(ctx, self.draft(rd)?)?;
        let exec = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        ops::call(
            ctx,
            exec,
            exec::hash(),
            &exec::decl().methods[4],
            encode(&surface),
        )?;
        let mut served = self.served.borrow_mut();
        served
            .iter_mut()
            .find(|it| it.node == rd)
            .ok_or(Error::Invalid)?
            .runs
            .clear();
        Ok(())
    }
}

impl Loaded {
    fn came(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
        let drafts = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let draft = ops::lookup(ctx, drafts, name)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        ctx.report(
            node,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[notebook::decl()],
        )?;
        self.served.borrow_mut().push(Served {
            node,
            draft,
            runs: BTreeMap::new(),
            replies: Vec::new(),
        });
        Ok(node)
    }

    fn draft(&self, rd: Rd) -> Result<Rd, Error> {
        self.served
            .borrow()
            .iter()
            .find(|it| it.node == rd)
            .map(|it| it.draft)
            .ok_or(Error::Invalid)
    }

    fn reply(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        let out = self.replies.open(ctx, DriverId(0), rd, bytes)?;
        let mut served = self.served.borrow_mut();
        let held =
            served.iter_mut().find(|it| it.node == rd).ok_or(Error::Invalid)?;
        held.replies.push(out);
        Ok(out)
    }

    fn execute(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        draft: Rd,
        source: &Source,
        cell: u64,
    ) -> Result<Rd, Error> {
        let index = usize::try_from(cell).map_err(|_| Error::Invalid)?;
        let range = source.cells.get(index).ok_or(Error::Invalid)?;
        self.admit(rd, cell)?;
        let surface = ops::where_is(ctx, draft)?;
        let exec = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
        let out = ops::call(
            ctx,
            exec,
            exec::hash(),
            &exec::decl().methods[2],
            encode(&exec::Line {
                label: format!("{surface}:cell {cell}"),
                surface,
                text: source.text[range.clone()].into(),
            }),
        )?;
        let result = decode(&ops::bytes(ctx, decode(&out)?)?)?;
        let run = notebook::Run {
            cell,
            from: range.start as u64,
            to: range.end as u64,
            generation: source.generation,
            result,
        };
        let bytes = encode(&run);
        self.served
            .borrow_mut()
            .iter_mut()
            .find(|it| it.node == rd)
            .ok_or(Error::Invalid)?
            .runs
            .insert(cell, run);
        self.reply(ctx, rd, bytes)
    }

    fn admit(&self, rd: Rd, cell: u64) -> Result<(), Error> {
        let served = self.served.borrow();
        let held =
            served.iter().find(|it| it.node == rd).ok_or(Error::Invalid)?;
        if !held.runs.contains_key(&cell) && held.runs.len() >= 4096 {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn reap(&self, ctx: &dyn Calls) {
        let gone: Vec<Rd> = self
            .served
            .borrow()
            .iter()
            .filter(|it| ops::info(ctx, it.draft).is_err())
            .map(|it| it.node)
            .collect();
        for node in gone {
            self.retire(ctx, node);
        }
    }

    fn retire(&self, ctx: &dyn Calls, node: Rd) {
        let mut served = self.served.borrow_mut();
        let Some(index) = served.iter().position(|it| it.node == node) else {
            return;
        };
        let held = served.remove(index);
        drop(served);
        for reply in held.replies {
            let _ = self.replies.close(ctx, reply);
        }
        let _ = ctx.unregister(node);
    }
}
