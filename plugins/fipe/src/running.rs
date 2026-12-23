//! Owner-ticked executions; observations never advance a Machine.

use alloc::{
    boxed::Box, collections::VecDeque, format, rc::Rc, string::String, vec::Vec,
};

use reovim_client_api::{exec, execution};
use reovim_kernel_interface::{
    Booted, Calls, DriverId, Error, Flags, Kind, Rd,
};
use reovim_sdk::encode;

use crate::{Fipe, Surface, empty_result, surface_home};

pub struct Run {
    surface: Surface,
    environment: Vec<(String, String)>,
    epoch: u64,
    phase: &'static str,
    steps: u64,
    interrupt: bool,
    stage: Option<Stage>,
}

enum Stage {
    /// The line, and what [`Fipe::learn`] says of it.
    Queued(exec::Line, Option<String>),
    Running(Box<crate::exec::Stepped>),
    Finished(Result<exec::LineResult, Error>),
}

impl Run {
    pub fn active(&self, surface: &Surface) -> bool {
        self.surface == *surface && active(self.phase)
    }
}

fn active(phase: &str) -> bool {
    matches!(phase, "queued" | "preparing" | "running")
}

impl Fipe {
    /// Construct a service before installing it in a Client.
    ///
    /// ```
    /// let service = reovim_plugin_fipe::Fipe::new();
    /// let module = service.booted();
    /// assert!(!module.drivers.is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// Its Module and Driver, bound by composition to the owner's Calls.
    ///
    /// See [`Self::new`].
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: alloc::vec![self.clone()] }
    }

    /// Advance at most 128 operations globally, only while allowed.
    ///
    /// Composition checks its elapsed budget and input readiness in
    /// `allowed`, between moves. One move can contain non-yielding work;
    /// this is not preemption. Returns whether any execution remains active.
    ///
    /// ```no_run
    /// # fn tick(service: &reovim_plugin_fipe::Fipe,
    /// # ctx: &dyn reovim_kernel_interface::Calls) {
    /// service.tick(ctx, || true).unwrap();
    /// # }
    /// ```
    ///
    /// # Errors
    /// Owner resource/notification failures; execution failures are retained.
    pub fn tick(
        &self,
        ctx: &dyn Calls,
        mut allowed: impl FnMut() -> bool,
    ) -> Result<bool, Error> {
        tick(self, ctx, &mut allowed)
    }
}

pub fn start(
    service: &Fipe,
    ctx: &dyn Calls,
    input: exec::Line,
) -> Result<Rd, Error> {
    let (_, surface) = surface_home(ctx, &input.surface)?;
    let late = service.learn(ctx, &surface, &input.text);
    let (executor, epoch) = service.take_executor(&surface)?;
    service.returned(&surface, epoch, executor)?;
    let previous: Vec<_> = service
        .running
        .borrow()
        .iter()
        .filter(|(_, run)| run.surface == surface)
        .map(|(rd, _)| *rd)
        .collect();
    for rd in previous {
        ctx.unregister(rd)?;
        service.running.borrow_mut().remove(&rd);
    }
    let home = *service.runs_home.get().ok_or(Error::Invalid)?;
    // Epochs also distinguish path-scoped surfaces whose rd is ROOT.
    let name = format!("{epoch}");
    let rd = ctx.register(DriverId(0), home, Some(&name))?;
    let flags = Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER);
    if let Err(error) = ctx.report(rd, flags, &[execution::decl()]) {
        let _ = ctx.unregister(rd);
        return Err(error);
    }
    if service.session_epoch(&surface) != Some(epoch) {
        let _ = ctx.unregister(rd);
        return Err(Error::Stale);
    }
    service.pending.borrow_mut().insert(surface.clone(), VecDeque::new());
    service.running.borrow_mut().insert(
        rd,
        Run {
            surface,
            environment: service.scope.snapshot(),
            epoch,
            phase: "queued",
            steps: 0,
            interrupt: false,
            stage: Some(Stage::Queued(input, late)),
        },
    );
    Ok(rd)
}

fn next(service: &Fipe) -> Option<Rd> {
    let runs = service.running.borrow();
    let ready =
        |(_, run): &(&Rd, &Run)| active(run.phase) && run.stage.is_some();
    let after = runs
        .iter()
        .filter(ready)
        .find(|(rd, _)| rd.0 > service.next_running.get());
    after.or_else(|| runs.iter().find(ready)).map(|(rd, _)| *rd)
}

impl execution::Api for Fipe {
    fn state(&self, _: &dyn Calls, rd: Rd) -> Result<execution::State, Error> {
        let runs = self.running.borrow();
        let run = runs.get(&rd).ok_or(Error::Gone)?;
        current(self, run)?;
        Ok(execution::State { phase: run.phase.into(), steps: run.steps })
    }

    fn result(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        let (surface, epoch, result) = {
            let runs = self.running.borrow();
            let run = runs.get(&rd).ok_or(Error::Gone)?;
            current(self, run)?;
            (run.surface.clone(), run.epoch, completed(run)?)
        };
        self.reply(ctx, rd, &surface, epoch, encode(&result))
    }

    fn interrupt(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let can_take = {
            let mut runs = self.running.borrow_mut();
            let run = runs.get_mut(&rd).ok_or(Error::Gone)?;
            current(self, run)?;
            run.interrupt = active(run.phase);
            run.interrupt && run.stage.is_some()
        };
        if can_take {
            advance(self, ctx, rd)?;
        }
        Ok(())
    }
}

fn current(service: &Fipe, run: &Run) -> Result<(), Error> {
    if service.session_epoch(&run.surface) == Some(run.epoch) {
        Ok(())
    } else {
        Err(Error::Stale)
    }
}

fn advance(service: &Fipe, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
    let (surface, epoch, stage, interrupted, environment) = {
        let mut runs = service.running.borrow_mut();
        let run = runs.get_mut(&rd).ok_or(Error::Gone)?;
        current(service, run)?;
        if matches!(run.stage, Some(Stage::Queued(..))) {
            run.phase = "preparing";
        }
        (
            run.surface.clone(),
            run.epoch,
            run.stage.take().ok_or(Error::Busy)?,
            run.interrupt,
            run.environment.clone(),
        )
    };
    let _scope = service.scope.enter(environment);
    let (mut executor, leased) = match service.take_session(&surface) {
        Ok(leased) => leased,
        Err(error) => {
            if let Some(run) = service.running.borrow_mut().get_mut(&rd) {
                run.stage = Some(stage);
            }
            return Err(error);
        }
    };
    let (mut stage, mut phase, steps) = move_one(
        service,
        ctx,
        &mut executor,
        &surface,
        epoch,
        stage,
        interrupted,
    );
    if service.session_epoch(&surface) != Some(epoch) {
        discard(ctx, &mut executor, stage);
        stage = Stage::Finished(Err(Error::Stale));
        phase = "stale";
    }
    let restored = service.returned(&surface, leased, executor);
    let mut runs = service.running.borrow_mut();
    let Some(run) = runs.get_mut(&rd) else { return Ok(()) };
    let previous = run.phase;
    run.stage = Some(stage);
    run.phase = if restored.is_err() { "stale" } else { phase };
    run.steps = steps.max(run.steps);
    let changed = previous != run.phase;
    drop(runs);
    if changed {
        ctx.changed(rd, Kind::Modify)?;
    }
    Ok(())
}

fn move_one(
    service: &Fipe,
    ctx: &dyn Calls,
    executor: &mut crate::exec::Executor,
    surface: &Surface,
    epoch: u64,
    stage: Stage,
    interrupted: bool,
) -> (Stage, &'static str, u64) {
    if interrupted {
        return cancelled(service, ctx, executor, surface, stage);
    }
    match stage {
        Stage::Queued(input, late) => {
            prepare(service, ctx, executor, &input, late.as_deref())
        }
        Stage::Running(run) => {
            resume(service, ctx, executor, surface, epoch, run)
        }
        Stage::Finished(result) => (Stage::Finished(result), "done", 0),
    }
}

fn prepare(
    service: &Fipe,
    ctx: &dyn Calls,
    executor: &mut crate::exec::Executor,
    input: &exec::Line,
    late: Option<&str>,
) -> (Stage, &'static str, u64) {
    let path =
        if input.label.is_empty() { &input.surface } else { &input.label };
    let budget = service.budget.borrow().parse().map_err(|_| Error::Invalid);
    let result = budget.and_then(|budget| {
        executor.prepare(
            ctx,
            path,
            &input.text,
            None,
            budget,
            !input.label.is_empty(),
        )
    });
    match result {
        Ok(mut run) => {
            run.line.diagnostics.push_str(late.unwrap_or_default());
            (Stage::Running(Box::new(run)), "running", 0)
        }
        Err(error) => (Stage::Finished(Err(error)), "failed", 0),
    }
}

fn resume(
    service: &Fipe,
    ctx: &dyn Calls,
    executor: &mut crate::exec::Executor,
    surface: &Surface,
    epoch: u64,
    mut run: Box<crate::exec::Stepped>,
) -> (Stage, &'static str, u64) {
    let result = executor.advance(ctx, &mut run);
    let steps = run.steps;
    if service.session_epoch(surface) != Some(epoch) {
        executor.interrupt(ctx, *run);
        return (Stage::Finished(Err(Error::Stale)), "stale", steps);
    }
    match result {
        Ok(false) => (Stage::Running(run), "running", steps),
        Ok(true) => {
            let result = executor.finish(ctx, *run).map(|(_, result)| result);
            let result =
                service.finish_files(ctx, surface, epoch, executor, result);
            let phase = if result.is_ok() { "done" } else { "failed" };
            (Stage::Finished(result), phase, steps)
        }
        Err(error) => {
            executor.interrupt(ctx, *run);
            (Stage::Finished(Err(error)), "failed", steps)
        }
    }
}

fn cancelled(
    service: &Fipe,
    ctx: &dyn Calls,
    executor: &mut crate::exec::Executor,
    surface: &Surface,
    stage: Stage,
) -> (Stage, &'static str, u64) {
    let mut steps = 0;
    if let Stage::Running(run) = stage {
        steps = run.steps;
        executor.interrupt(ctx, *run);
    }
    service.pending.borrow_mut().remove(surface);
    let mut result = empty_result();
    result.tier = 2;
    result.fault = String::from("interrupted");
    (Stage::Finished(Ok(result)), "interrupted", steps)
}

pub fn retire(service: &Fipe, ctx: &dyn Calls, surface: &Surface) {
    let ids: Vec<_> = service
        .running
        .borrow()
        .iter()
        .filter(|(_, run)| run.surface == *surface)
        .map(|(rd, _)| *rd)
        .collect();
    for rd in ids {
        let _ = execution::Api::interrupt(service, ctx, rd);
    }
}

fn discard(
    ctx: &dyn Calls,
    executor: &mut crate::exec::Executor,
    stage: Stage,
) {
    match stage {
        Stage::Running(run) => executor.interrupt(ctx, *run),
        Stage::Finished(Ok(result)) => crate::retire_stream(ctx, result.stream),
        Stage::Queued(..) | Stage::Finished(Err(_)) => {}
    }
}

pub fn forget(service: &Fipe, ctx: &dyn Calls, surface: &Surface) {
    let ids: Vec<_> = service
        .running
        .borrow()
        .iter()
        .filter(|(_, run)| run.surface == *surface)
        .map(|(rd, _)| *rd)
        .collect();
    for rd in ids {
        let _ = ctx.unregister(rd);
        service.running.borrow_mut().remove(&rd);
    }
}

fn tick(
    service: &Fipe,
    ctx: &dyn Calls,
    allowed: &mut dyn FnMut() -> bool,
) -> Result<bool, Error> {
    service.reap(ctx);
    for _ in 0..128 {
        if !allowed() {
            break;
        }
        let Some(rd) = next(service) else { break };
        service.next_running.set(rd.0);
        advance(service, ctx, rd)?;
    }
    Ok(service.running.borrow().values().any(|run| active(run.phase)))
}

fn completed(run: &Run) -> Result<exec::LineResult, Error> {
    let Some(Stage::Finished(result)) = &run.stage else {
        return Err(Error::Busy);
    };
    result.clone()
}
