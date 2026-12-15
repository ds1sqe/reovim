#![no_std]
#![forbid(unsafe_code)]
//! Cell execution and retained results for this Client's drafts.
//!
//! Load [`boot`] at `/self/notebook`, then resolve a draft's name there.
//! Calls use public Buffer operations and the draft's exec surface.

extern crate alloc;

mod output;
mod running;
mod runtime;
mod source;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::{diagnostics, exec, looks, notebook};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::{Typed, cell, decode, encode, ops, walk::ROOT};

use source::Source;

/// The notebook service, ready to load at `/self/notebook`.
///
/// ```
/// let service = reovim_plugin_notebook::boot();
/// assert!(!service.drivers.is_empty());
/// ```
#[must_use]
pub fn boot() -> Booted {
    Notebook::new().booted()
}

struct Served {
    node: Rd,
    draft: Rd,
    looks: Rd,
    diagnostics: Rd,
    source: Option<Source>,
    runs: BTreeMap<u64, Stored>,
    replies: Vec<(Rd, u64)>,
    epoch: u64,
}

struct Stored {
    run: notebook::Run,
    text: String,
    stale: bool,
    runtime_current: bool,
}

#[derive(Default)]
/// Cell execution service retained by its Client composition.
pub struct Notebook {
    served: RefCell<Vec<Served>>,
    replies: cell::Cells,
    running: RefCell<BTreeMap<Rd, running::Run>>,
}

impl Module for Notebook {
    fn stop(&self) {
        self.running.borrow_mut().clear();
        self.served.borrow_mut().clear();
    }

    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

impl Driver for Notebook {
    fn lookup(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            return Reply::err(Error::Unsupported);
        }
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
        if api == reovim_client_api::execution::hash() {
            return reovim_client_api::execution::dispatch(
                self,
                ctx,
                Rd(h),
                method,
                input,
            )
            .into();
        }
        if api == looks::hash() {
            return looks::dispatch(self, ctx, Rd(h), method, input).into();
        }
        if api == diagnostics::hash() {
            return diagnostics::dispatch(self, ctx, Rd(h), method, input)
                .into();
        }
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
        self.current_reply(Rd(h))
            .and_then(|()| self.replies.read(ctx, Rd(h), at, len))
            .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        if self.running.borrow().contains_key(&Rd(h)) {
            return Reply::ok(());
        }
        for served in self.served.borrow_mut().iter_mut() {
            served.replies.retain(|(rd, _)| *rd != Rd(h));
        }
        self.replies.close(ctx, Rd(h)).into()
    }
}

impl notebook::Api for Notebook {
    fn start(&self, ctx: &dyn Calls, rd: Rd, cell: u64) -> Result<Rd, Error> {
        running::start(self, ctx, rd, running::Mode::One(cell))
    }

    fn start_at(&self, ctx: &dyn Calls, rd: Rd, at: u64) -> Result<Rd, Error> {
        running::start(self, ctx, rd, running::Mode::At(at))
    }

    fn start_next(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
    ) -> Result<Rd, Error> {
        running::start(self, ctx, rd, running::Mode::Next(at))
    }

    fn start_all(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        running::start(self, ctx, rd, running::Mode::All)
    }

    fn run(&self, ctx: &dyn Calls, rd: Rd, cell: u64) -> Result<Rd, Error> {
        let draft = self.draft(rd)?;
        let source = Source::read(ctx, draft)?;
        let run = self.execute(ctx, rd, draft, &source, cell)?;
        self.reply(ctx, rd, encode(&run))
    }

    fn run_at(&self, ctx: &dyn Calls, rd: Rd, byte: u64) -> Result<Rd, Error> {
        let draft = self.draft(rd)?;
        let source = Source::read(ctx, draft)?;
        let cell = source.at(byte)? as u64;
        let run = self.execute(ctx, rd, draft, &source, cell)?;
        self.reply(ctx, rd, encode(&run))
    }

    fn run_next(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        byte: u64,
    ) -> Result<Rd, Error> {
        let draft = self.draft(rd)?;
        let source = Source::read(ctx, draft)?;
        let index = source.at(byte)?;
        let at = source.cells.get(index + 1).map_or(byte, |r| r.start as u64);
        let run = self.execute(ctx, rd, draft, &source, index as u64)?;
        self.reply(ctx, rd, encode(&notebook::Next { run, at }))
    }

    fn run_all(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        let cells = execute_all(self, ctx, rd)?;
        self.reply(ctx, rd, encode(&cells))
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
            .map(|stored| summary(&stored.run))
            .collect();
        self.reply(ctx, rd, encode(&notebook::Cells { runs }))
    }

    fn result(&self, ctx: &dyn Calls, rd: Rd, cell: u64) -> Result<Rd, Error> {
        let bytes = {
            let served = self.served.borrow();
            let held =
                served.iter().find(|it| it.node == rd).ok_or(Error::Invalid)?;
            encode(&held.runs.get(&cell).ok_or(Error::Invalid)?.run)
        };
        self.reply(ctx, rd, bytes)
    }

    fn restart(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let epoch = self.epoch(rd)?;
        let next = epoch.checked_add(1).ok_or(Error::NoSpace)?;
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
        let held =
            served.iter_mut().find(|it| it.node == rd).ok_or(Error::Invalid)?;
        if held.epoch != epoch {
            return Err(Error::Stale);
        }
        held.epoch = next;
        held.runs.clear();
        held.source = None;
        drop(served);
        self.changed(ctx, rd)
    }
}

impl Notebook {
    fn came(&self, ctx: &dyn Calls, home: Rd, name: &str) -> Result<Rd, Error> {
        let drafts = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let draft = ops::lookup(ctx, drafts, name)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        ctx.report(
            node,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[notebook::decl()],
        )?;
        let looks = ctx.register(DriverId(0), node, Some("looks"))?;
        ctx.report(looks, Flags::READ, &[looks::decl()])?;
        let diagnostics =
            ctx.register(DriverId(0), node, Some("diagnostics"))?;
        ctx.report(diagnostics, Flags::READ, &[diagnostics::decl()])?;
        self.served.borrow_mut().push(Served {
            node,
            draft,
            looks,
            diagnostics,
            source: None,
            runs: BTreeMap::new(),
            replies: Vec::new(),
            epoch: 0,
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
        let epoch = self.epoch(rd)?;
        let out = self.replies.open(ctx, DriverId(0), rd, bytes)?;
        if self.epoch(rd) != Ok(epoch) {
            let _ = self.replies.close(ctx, out);
            return Err(Error::Stale);
        }
        let mut served = self.served.borrow_mut();
        let held =
            served.iter_mut().find(|it| it.node == rd).ok_or(Error::Invalid)?;
        held.replies.push((out, epoch));
        Ok(out)
    }

    fn epoch(&self, rd: Rd) -> Result<u64, Error> {
        self.served
            .borrow()
            .iter()
            .find(|it| it.node == rd)
            .map(|it| it.epoch)
            .ok_or(Error::Invalid)
    }

    fn current_reply(&self, rd: Rd) -> Result<(), Error> {
        let stale = self.served.borrow().iter().any(|held| {
            held.replies
                .iter()
                .any(|(reply, epoch)| *reply == rd && *epoch != held.epoch)
        });
        if stale { Err(Error::Stale) } else { Ok(()) }
    }

    fn execute(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        draft: Rd,
        source: &Source,
        cell: u64,
    ) -> Result<notebook::Run, Error> {
        running::idle(self, rd)?;
        let epoch = self.epoch(rd)?;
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
        let bytes = ops::bytes(ctx, decode(&out)?)?;
        if !reovim_kernel_interface::value::fits(
            &bytes,
            &exec::LineResult::ty(),
        ) {
            return Err(Error::Invalid);
        }
        let result = decode(&bytes)?;
        if source::generation(ctx, draft)? != source.generation {
            return Err(Error::Stale);
        }
        let run = notebook::Run {
            cell,
            from: range.start as u64,
            to: range.end as u64,
            generation: source.generation,
            result,
        };

        let mut served = self.served.borrow_mut();
        let held =
            served.iter_mut().find(|it| it.node == rd).ok_or(Error::Invalid)?;
        if held.epoch != epoch {
            return Err(Error::Stale);
        }
        held.runs.insert(
            cell,
            Stored {
                run: run.clone(),
                text: source.text[range.clone()].into(),
                stale: false,
                runtime_current: true,
            },
        );
        if held
            .source
            .as_ref()
            .is_some_and(|cached| cached.generation != source.generation)
        {
            held.source = None;
        }
        drop(served);
        self.changed(ctx, rd)?;
        if self.epoch(rd) != Ok(epoch) {
            return Err(Error::Stale);
        }
        Ok(run)
    }

    fn changed(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let (looks, diagnostics) = self
            .served
            .borrow()
            .iter()
            .find(|it| it.node == rd)
            .map(|held| (held.looks, held.diagnostics))
            .ok_or(Error::Invalid)?;
        ctx.changed(diagnostics, Kind::Modify)?;
        ctx.changed(looks, Kind::Modify)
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
        running::retire(self, ctx, node);
        for (reply, _) in held.replies {
            let _ = self.replies.close(ctx, reply);
        }
        let _ = ctx.unregister(node);
    }
}

const fn summary(run: &notebook::Run) -> notebook::Ran {
    notebook::Ran {
        cell: run.cell,
        from: run.from,
        to: run.to,
        generation: run.generation,
        tier: run.result.tier,
    }
}

fn execute_all(
    loaded: &Notebook,
    ctx: &dyn Calls,
    rd: Rd,
) -> Result<notebook::Cells, Error> {
    let draft = loaded.draft(rd)?;
    let source = Source::read(ctx, draft)?;
    if source.cells.len() > 4096 {
        return Err(Error::NoSpace);
    }
    let mut runs = Vec::new();
    for index in 0..source.cells.len() {
        let run = loaded.execute(ctx, rd, draft, &source, index as u64)?;
        let failed = run.result.tier != 0;
        runs.push(summary(&run));
        if failed {
            break;
        }
    }
    Ok(notebook::Cells { runs })
}
