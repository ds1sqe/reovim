//! Retained observations of the owner's stepped Fipe execution.

use alloc::{format, rc::Rc, vec::Vec};

use reovim_client_api::{exec, execution, notebook};
use reovim_kernel_interface::{Booted, Calls, DriverId, Error, Flags, Rd};
use reovim_sdk::{Typed, cell, decode, encode, ops, walk::ROOT};

use crate::{Notebook, Stored, source::Source, summary};

#[derive(Clone, Copy)]
pub enum Mode {
    One(u64),
    At(u64),
    Next(u64),
    All,
}

#[derive(Clone)]
pub struct Run {
    node: Rd,
    draft: Rd,
    epoch: u64,
    source: Rc<Source>,
    cell: usize,
    mode: Mode,
    at: u64,
    execution: Rd,
    completed: Vec<notebook::Ran>,
    stops: u64,
    result: Option<Result<Vec<u8>, Error>>,
    state: execution::State,
}

impl Notebook {
    /// Retain this service to tick it outside frame construction.
    ///
    /// ```
    /// let notebook = reovim_plugin_notebook::Notebook::new();
    /// let module = notebook.booted();
    /// assert!(!module.drivers.is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// Bind this retained service in the Client; see [`Self::new`].
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: alloc::vec![self.clone()] }
    }

    /// Publish completed executions; this never advances a Machine.
    ///
    /// ```no_run
    /// # fn tick(service: &reovim_plugin_notebook::Notebook,
    /// # ctx: &dyn reovim_kernel_interface::Calls) {
    /// service.tick(ctx);
    /// # }
    /// ```
    pub fn tick(&self, ctx: &dyn Calls) {
        tick(self, ctx);
    }
}

pub fn idle(service: &Notebook, node: Rd) -> Result<(), Error> {
    if service.running.borrow().values().any(|run| {
        run.node == node
            && run.result.is_none()
            && service.epoch(node) == Ok(run.epoch)
    }) {
        return Err(Error::Busy);
    }
    Ok(())
}

pub fn start(
    service: &Notebook,
    ctx: &dyn Calls,
    node: Rd,
    mode: Mode,
) -> Result<Rd, Error> {
    idle(service, node)?;
    let draft = service.draft(node)?;
    let epoch = service.epoch(node)?;
    let source = Source::read(ctx, draft)?;
    let cell = match mode {
        Mode::One(cell) => usize::try_from(cell).map_err(|_| Error::Invalid)?,
        Mode::At(at) | Mode::Next(at) => source.at(at)?,
        Mode::All => 0,
    };
    if source.cells.len() > 4096 {
        return Err(Error::NoSpace);
    }
    service.admit(node, cell as u64)?;
    let at = source.cells.get(cell + 1).map_or(0, |r| r.start as u64);
    let execution = begin(ctx, draft, &source, cell)?;
    if service.epoch(node) != Ok(epoch) {
        let _ = interrupt(ctx, execution);
        return Err(Error::Stale);
    }
    retire(service, ctx, node);
    let rd = match ctx.register(DriverId(0), node, Some("execution")) {
        Ok(rd) => rd,
        Err(error) => {
            let _ = interrupt(ctx, execution);
            return Err(error);
        }
    };
    let flags = Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER);
    if let Err(error) = ctx.report(rd, flags, &[execution::decl()]) {
        let _ = interrupt(ctx, execution);
        let _ = ctx.unregister(rd);
        return Err(error);
    }
    if service.epoch(node) != Ok(epoch) {
        let _ = interrupt(ctx, execution);
        let _ = ctx.unregister(rd);
        return Err(Error::Stale);
    }
    service.running.borrow_mut().insert(
        rd,
        Run {
            node,
            draft,
            epoch,
            source: Rc::new(source),
            cell,
            mode,
            at,
            execution,
            completed: Vec::new(),
            stops: 0,
            result: None,
            state: execution::State { phase: "queued".into(), steps: 0 },
        },
    );
    service.changed(ctx, node)?;
    Ok(rd)
}

fn begin(
    ctx: &dyn Calls,
    draft: Rd,
    source: &Source,
    cell: usize,
) -> Result<Rd, Error> {
    let range = source.cells.get(cell).ok_or(Error::Invalid)?;
    let surface = ops::where_is(ctx, draft)?;
    let exec = cell::resolve(ctx, ROOT, "/self/fipe/exec")?;
    decode(&ops::call(
        ctx,
        exec,
        exec::hash(),
        &exec::decl().methods[5],
        encode(&exec::Line {
            label: format!("{surface}:cell {cell}"),
            surface,
            text: source.text[range.clone()].into(),
        }),
    )?)
}

fn call(ctx: &dyn Calls, rd: Rd, method: usize) -> Result<Vec<u8>, Error> {
    ops::call(
        ctx,
        rd,
        execution::hash(),
        &execution::decl().methods[method],
        encode(&()),
    )
}

fn interrupt(ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
    call(ctx, rd, 2).map(|_| ())
}

fn poll(
    service: &Notebook,
    ctx: &dyn Calls,
    run: &mut Run,
) -> Result<(), Error> {
    current(service, run)?;
    run.state = decode(&call(ctx, run.execution, 0)?)?;
    run.state.steps = run.state.steps.saturating_add(run.stops);
    if matches!(run.state.phase.as_str(), "queued" | "preparing" | "running") {
        return Ok(());
    }
    let reply = decode(&call(ctx, run.execution, 1)?)?;
    let bytes = ops::bytes(ctx, reply)?;
    if !reovim_kernel_interface::value::fits(&bytes, &exec::LineResult::ty()) {
        return Err(Error::Invalid);
    }
    let result: exec::LineResult = decode(&bytes)?;
    let source = Source::read(ctx, run.draft)?;
    let range = run.source.cells.get(run.cell).ok_or(Error::Invalid)?;
    if source.cells.get(run.cell) != Some(range)
        || source.text.get(range.clone()) != run.source.text.get(range.clone())
    {
        return Err(Error::Stale);
    }
    current(service, run)?;
    let completed = notebook::Run {
        cell: run.cell as u64,
        from: range.start as u64,
        to: range.end as u64,
        generation: run.source.generation,
        result,
    };
    install(service, run, source, &completed)?;
    run.completed.push(summary(&completed));
    finish(service, ctx, run, completed)?;
    service.changed(ctx, run.node)?;
    current(service, run)
}

fn install(
    service: &Notebook,
    run: &Run,
    source: Source,
    completed: &notebook::Run,
) -> Result<(), Error> {
    let mut served = service.served.borrow_mut();
    let held =
        served.iter_mut().find(|it| it.node == run.node).ok_or(Error::Stale)?;
    if held.epoch != run.epoch || held.draft != run.draft {
        return Err(Error::Stale);
    }
    let range = run.source.cells[run.cell].clone();
    held.runs.insert(
        run.cell as u64,
        Stored {
            run: completed.clone(),
            text: run.source.text[range].into(),
            stale: false,
            runtime_current: true,
        },
    );
    held.source = Some(source);
    Ok(())
}

fn finish(
    service: &Notebook,
    ctx: &dyn Calls,
    run: &mut Run,
    completed: notebook::Run,
) -> Result<(), Error> {
    if matches!(run.mode, Mode::All)
        && completed.result.tier == 0
        && run.cell + 1 < run.source.cells.len()
    {
        current(service, run)?;
        run.stops = run.state.steps;
        run.cell += 1;
        run.execution = begin(ctx, run.draft, &run.source, run.cell)?;
        run.state.phase = "queued".into();
        return Ok(());
    }
    let bytes = match run.mode {
        Mode::Next(previous) => encode(&notebook::Next {
            run: completed,
            at: if run.at == 0 { previous } else { run.at },
        }),
        Mode::All => encode(&notebook::Cells { runs: run.completed.clone() }),
        Mode::One(_) | Mode::At(_) => encode(&completed),
    };
    run.result = Some(Ok(bytes));
    Ok(())
}

fn current(service: &Notebook, run: &Run) -> Result<(), Error> {
    if service.epoch(run.node) != Ok(run.epoch)
        || service.draft(run.node) != Ok(run.draft)
    {
        return Err(Error::Stale);
    }
    Ok(())
}

impl execution::Api for Notebook {
    fn state(&self, _: &dyn Calls, rd: Rd) -> Result<execution::State, Error> {
        let runs = self.running.borrow();
        let run = runs.get(&rd).ok_or(Error::Gone)?;
        current(self, run)?;
        Ok(run.state.clone())
    }

    fn result(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        let (node, bytes) = {
            let runs = self.running.borrow();
            let run = runs.get(&rd).ok_or(Error::Gone)?;
            current(self, run)?;
            (run.node, run.result.as_ref().ok_or(Error::Busy)?.clone()?)
        };
        self.reply(ctx, node, bytes)
    }

    fn interrupt(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let execution = {
            let runs = self.running.borrow();
            let run = runs.get(&rd).ok_or(Error::Gone)?;
            current(self, run)?;
            run.result.is_none().then_some(run.execution)
        };
        execution.map_or(Ok(()), |rd| interrupt(ctx, rd))
    }
}

pub fn retire(service: &Notebook, ctx: &dyn Calls, node: Rd) {
    let ids: Vec<_> = service
        .running
        .borrow()
        .iter()
        .filter(|(_, run)| run.node == node)
        .map(|(rd, run)| (*rd, run.execution))
        .collect();
    for (rd, execution) in ids {
        let _ = interrupt(ctx, execution);
        let _ = ctx.unregister(rd);
        service.running.borrow_mut().remove(&rd);
    }
}

pub fn pending(service: &Notebook, node: Rd) -> Option<(usize, Rc<Source>)> {
    service
        .running
        .borrow()
        .values()
        .find(|run| {
            run.node == node
                && run.result.is_none()
                && current(service, run).is_ok()
        })
        .map(|run| (run.cell, run.source.clone()))
}

fn tick(service: &Notebook, ctx: &dyn Calls) {
    service.reap(ctx);
    let ready: Vec<_> = service
        .running
        .borrow()
        .iter()
        .filter(|(_, run)| run.result.is_none())
        .map(|(rd, run)| (*rd, run.clone()))
        .collect();
    for (rd, mut run) in ready {
        let result = poll(service, ctx, &mut run);
        let failed = result.is_err();
        let node = run.node;
        if let Err(error) = result {
            let _ = interrupt(ctx, run.execution);
            run.result = Some(Err(error));
            run.state.phase = failure(error).into();
        }
        if service.running.borrow().contains_key(&rd) {
            service.running.borrow_mut().insert(rd, run);
        }
        if failed {
            let _ = service.changed(ctx, node);
        }
    }
}

const fn failure(error: Error) -> &'static str {
    if matches!(error, Error::Stale) { "stale" } else { "failed" }
}
