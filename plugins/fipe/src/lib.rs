#![no_std]
#![forbid(unsafe_code)]
//! The Client's Fipe executor, independent of display regions.

extern crate alloc;

pub mod analysis;
mod command;
mod commands;
mod exec;
mod export;
mod published;
mod replies;
mod running;
mod scope;
mod value;
mod words;
mod write;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::fmt::Write as _;

use reovim_client_api::exec as execution;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply,
    Rights, part,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, encode, ops};

/// The executor service, loaded by assembly at `/self/fipe`.
///
/// ```
/// let service = reovim_plugin_fipe::boot();
/// assert_eq!(service.drivers.len(), 1);
/// ```
#[must_use]
pub fn boot() -> Booted {
    Fipe::new().booted()
}

/// A Client-owned Fipe service, retained by composition to tick executions.
///
/// ```
/// let service = reovim_plugin_fipe::Fipe::new();
/// let module = service.booted();
/// assert!(!module.drivers.is_empty());
/// ```
#[derive(Default)]
pub struct Fipe {
    startup: Cell<Option<StartupObserver>>,
    budget_rd: OnceCell<Rd>,
    interfaces_rd: OnceCell<Rd>,
    interfaces: RefCell<String>,
    scope: scope::Scope,
    budget: RefCell<String>,
    paths_rd: OnceCell<Rd>,
    paths: RefCell<String>,
    declarations: RefCell<Option<fipe::decl::Declarations>>,
    /// The apis found on the tree, which `declarations` has as well.
    published: RefCell<Vec<exec::Api>>,
    executors: RefCell<BTreeMap<Surface, Session>>,
    epoch: Cell<u64>,
    replies: RefCell<BTreeMap<Rd, (Surface, u64)>>,
    pending: RefCell<BTreeMap<Surface, VecDeque<Pending>>>,
    exports: RefCell<BTreeMap<Rd, export::Export>>,
    roots: RefCell<BTreeMap<Rd, Surface>>,
    cells: Rc<cell::Cells>,
    running: RefCell<BTreeMap<Rd, running::Run>>,
    runs_home: OnceCell<Rd>,
    next_running: Cell<u64>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Surface {
    rd: Rd,
    path: String,
}

struct Session {
    epoch: u64,
    executor: Option<exec::Executor>,
}

struct Pending {
    path: String,
    text: String,
    load: bool,
    budget: u64,
    environment: Vec<(String, String)>,
}

const MAX_PENDING_FILES: usize = 64;
const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;

impl Module for Fipe {
    fn stop(&self) {
        self.running.borrow_mut().clear();
        self.executors.borrow_mut().clear();
        self.pending.borrow_mut().clear();
    }

    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let interfaces = ctx.register(DriverId(0), home, Some("interfaces"))?;
        ctx.report(interfaces, Flags::READ.union(Flags::WRITE), &[])?;
        self.interfaces_rd.set(interfaces).map_err(|_| Error::Invalid)?;
        let exec = ctx.register(DriverId(0), home, Some("exec"))?;
        ctx.report(
            exec,
            Flags::WRITE.union(Flags::CONTAINER),
            &[execution::decl()],
        )?;
        let runs = ctx.register(DriverId(0), home, Some("executions"))?;
        ctx.report(runs, Flags::READ.union(Flags::CONTAINER), &[])?;
        self.runs_home.set(runs).map_err(|_| Error::Invalid)?;
        let scope = ctx.register(DriverId(0), home, Some("scope"))?;
        ctx.report(scope, Flags::READ, &[reovim_sdk::env::env::decl()])?;
        let budget = ctx.register(DriverId(0), home, Some("budget"))?;
        ctx.report(budget, Flags::READ.union(Flags::WRITE), &[])?;
        self.budget_rd.set(budget).map_err(|_| Error::Invalid)?;
        self.budget.replace("1000000".into());
        let paths = ctx.register(DriverId(0), home, Some("paths"))?;
        ctx.report(paths, Flags::READ, &[])?;
        self.paths_rd.set(paths).map_err(|_| Error::Invalid)
    }
}

impl Driver for Fipe {
    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.reap(ctx);
        if api == reovim_sdk::env::env::hash() {
            return reovim_sdk::env::env::dispatch(
                self,
                ctx,
                Rd(rd),
                method,
                input,
            )
            .into();
        }
        if api == reovim_client_api::execution::hash() {
            return reovim_client_api::execution::dispatch(
                self,
                ctx,
                Rd(rd),
                method,
                input,
            )
            .into();
        }
        if api == execution::hash() {
            return self.observed_execution(ctx, Rd(rd), method, input).into();
        }
        self.function(ctx, Rd(rd), api, method, input).into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.interfaces_rd.get() == Some(&Rd(rd)) {
            return Reply::ok(part(
                self.interfaces.borrow().as_bytes(),
                at,
                len,
            ));
        }
        if self.budget_rd.get() == Some(&Rd(rd)) {
            return Reply::ok(part(self.budget.borrow().as_bytes(), at, len));
        }
        if self.paths_rd.get() == Some(&Rd(rd)) {
            return Reply::ok(part(self.paths.borrow().as_bytes(), at, len));
        }
        self.current_reply(Rd(rd))
            .and_then(|()| self.cells.read(ctx, Rd(rd), at, len))
            .into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
        if self.interfaces_rd.get() == Some(&Rd(rd)) && at == 0 {
            return self.set_interfaces(ctx, Rd(rd), bytes).into();
        }
        if self.budget_rd.get() != Some(&Rd(rd)) || at != 0 {
            return Reply::err(Error::Unsupported);
        }
        let Ok(text) = core::str::from_utf8(bytes) else {
            return Reply::err(Error::Invalid);
        };
        if text.is_empty()
            || !text.bytes().all(|b| b.is_ascii_digit())
            || text.parse::<u64>().is_err()
        {
            return Reply::err(Error::Invalid);
        }
        self.budget.replace(text.into());
        ctx.changed(Rd(rd), reovim_kernel_interface::Kind::Modify)
            .map(|()| bytes.len())
            .into()
    }

    fn close(&self, ctx: &dyn Calls, rd: u64) -> Reply<()> {
        if self.running.borrow().contains_key(&Rd(rd)) {
            return Reply::ok(());
        }
        self.replies.borrow_mut().remove(&Rd(rd));
        self.cells.close(ctx, Rd(rd)).into()
    }
}

impl reovim_sdk::env::env::Api for Fipe {
    fn get(
        &self,
        _: &dyn Calls,
        _: Rd,
        key: String,
    ) -> Result<reovim_sdk::env::Entry, Error> {
        let value = self.scope.get(&key);
        Ok(reovim_sdk::env::Entry {
            set: value.is_some(),
            value: value.unwrap_or_default(),
        })
    }

    fn set(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: reovim_sdk::env::Set,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

impl execution::Api for Fipe {
    fn start(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        input: execution::Line,
    ) -> Result<Rd, Error> {
        running::start(self, ctx, input)
    }

    fn restart(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        path: String,
    ) -> Result<(), Error> {
        let (_, surface) = surface_home(ctx, &path)?;
        if self
            .executors
            .borrow()
            .get(&surface)
            .is_some_and(|session| session.executor.is_none())
            && !self.running.borrow().values().any(|run| run.active(&surface))
        {
            return Err(Error::Busy);
        }
        let result = self.retire(ctx, &surface);
        self.refresh_paths(ctx);
        result
    }

    fn metadata(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        surface: String,
    ) -> Result<Rd, Error> {
        let (_, surface) = surface_home(ctx, &surface)?;
        let (executor, epoch) = self.take_executor(&surface)?;
        let metadata = execution::Metadata { commands: executor.metadata() };
        self.returned(&surface, epoch, executor)?;
        self.reply(ctx, rd, &surface, epoch, encode(&metadata))
    }

    fn line(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        input: execution::Line,
    ) -> Result<Rd, Error> {
        let budget =
            self.budget.borrow().parse().map_err(|_| Error::Invalid)?;
        let (_, surface) = surface_home(ctx, &input.surface)?;
        let late = self.learn(ctx, &surface, &input.text);
        let (mut executor, epoch) = self.take_executor(&surface)?;
        self.pending.borrow_mut().insert(surface.clone(), VecDeque::new());
        let mut result = executor.line(ctx, &input.label, &input.text, budget);
        if let (Ok(result), Some(late)) = (&mut result, late) {
            result.diagnostics.push_str(&late);
        }
        let result =
            self.finish_files(ctx, &surface, epoch, &mut executor, result);
        self.returned(&surface, epoch, executor)?;
        self.reply(ctx, rd, &surface, epoch, encode(&result?))
    }

    fn load(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        input: execution::File,
    ) -> Result<Rd, Error> {
        self.execute(ctx, rd, &input, true)
    }

    fn source(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        input: execution::File,
    ) -> Result<Rd, Error> {
        self.execute(ctx, rd, &input, false)
    }
}

impl Fipe {
    /// Bind bounded, non-I/O startup observations without changing execution.
    ///
    /// The callback receives phase enter/leave and must not call this service.
    ///
    /// ```
    /// let service = reovim_plugin_fipe::Fipe::new();
    /// service.observe_startup(Some(|_phase, _enter| {}));
    /// ```
    pub fn observe_startup(&self, observer: Option<fn(&str, bool)>) {
        self.startup.set(observer);
    }

    fn observed_execution(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        startup_observed(self.startup.get(), "fipe.operation", || {
            execution::dispatch(self, ctx, rd, method, input)
        })
    }

    fn set_interfaces(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        if bytes.len() > 65536 {
            return Err(Error::Invalid);
        }
        let text = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        self.interfaces.replace(text.into());
        ctx.changed(rd, reovim_kernel_interface::Kind::Modify)?;
        Ok(bytes.len())
    }

    /// Retire only a Gone or a different identity; transient lookup failures
    /// cannot prove that a Session's Buffer has disappeared.
    fn reap(&self, ctx: &dyn Calls) {
        let stale: Vec<_> = self
            .executors
            .borrow()
            .keys()
            .filter(|surface| {
                surface.rd != ROOT
                    && match cell::resolve(ctx, ROOT, &surface.path) {
                        Ok(rd) => rd != surface.rd,
                        Err(Error::Gone) => true,
                        _ => false,
                    }
            })
            .cloned()
            .collect();
        if stale.is_empty() {
            return;
        }
        // Cleanup failure must not block calls on unrelated surfaces.
        for surface in stale {
            let _ = self.retire(ctx, &surface);
            running::forget(self, ctx, &surface);
        }
        self.refresh_paths(ctx);
    }

    fn retire(&self, ctx: &dyn Calls, surface: &Surface) -> Result<(), Error> {
        let roots: Vec<_> = self
            .roots
            .borrow()
            .iter()
            .filter(|(_, owner)| *owner == surface)
            .map(|(rd, _)| *rd)
            .collect();
        for root in roots {
            unregister_root(ctx, root)?;
            self.roots.borrow_mut().remove(&root);
        }
        self.exports.borrow_mut().retain(|_, e| e.surface != *surface);
        self.pending.borrow_mut().remove(surface);
        running::retire(self, ctx, surface);
        self.executors.borrow_mut().remove(surface);
        Ok(())
    }

    fn refresh_paths(&self, ctx: &dyn Calls) {
        let paths: Vec<_> = self
            .roots
            .borrow()
            .keys()
            .filter_map(|rd| ops::where_is(ctx, *rd).ok())
            .collect();
        self.paths.replace(
            paths.join("\n") + if paths.is_empty() { "" } else { "\n" },
        );
    }

    fn take_executor(
        &self,
        surface: &Surface,
    ) -> Result<(exec::Executor, u64), Error> {
        if self.running.borrow().values().any(|run| run.active(surface)) {
            return Err(Error::Busy);
        }
        self.take_session(surface)
    }

    fn take_session(
        &self,
        surface: &Surface,
    ) -> Result<(exec::Executor, u64), Error> {
        let mut executors = self.executors.borrow_mut();
        if !executors.contains_key(surface) {
            let mut executor = new_executor(
                &surface.path,
                self.cells.clone(),
                self.declared()?,
                self.startup.get(),
            )?;
            executor.scope = self.scope.clone();
            executor.apis.extend(self.published.borrow().iter().cloned());
            let epoch =
                self.epoch.get().checked_add(1).ok_or(Error::NoSpace)?;
            self.epoch.set(epoch);
            executors.insert(
                surface.clone(),
                Session { epoch, executor: Some(executor) },
            );
        }
        let session = executors.get_mut(surface).ok_or(Error::Stale)?;
        let epoch = session.epoch;
        let mut executor = session.executor.take().ok_or(Error::Busy)?;
        executor.loaded = self
            .exports
            .borrow()
            .values()
            .filter(|export| export.surface == *surface)
            .map(export::Export::command)
            .collect();
        Ok((executor, epoch))
    }

    fn execute(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        input: &execution::File,
        load: bool,
    ) -> Result<Rd, Error> {
        let (home, surface) = surface_home(ctx, &input.surface)?;
        let cwd = reovim_sdk::env::get(ctx, home, "cwd")?
            .unwrap_or_else(|| "/".into());
        let cwd = cell::resolve(ctx, ROOT, &cwd)?;
        let target = cell::resolve(ctx, cwd, &input.path)?;
        let path = ops::where_is(ctx, target)?;
        let text = exec::read(ctx, &path)?;
        let budget =
            self.budget.borrow().parse().map_err(|_| Error::Invalid)?;
        let pending = Pending {
            path,
            text,
            load,
            budget,
            environment: self.scope.snapshot(),
        };
        let Some(pending) = self.queue_file(&surface, pending)? else {
            let epoch = self.session_epoch(&surface).ok_or(Error::Stale)?;
            return self.reply(
                ctx,
                rd,
                &surface,
                epoch,
                encode(&empty_result()),
            );
        };
        let late = self.learn(ctx, &surface, &pending.text);
        let (mut executor, epoch) = self.take_executor(&surface)?;
        self.pending.borrow_mut().insert(surface.clone(), VecDeque::new());
        let mut result =
            self.file_result(ctx, &surface, epoch, &mut executor, &pending);
        if let (Ok(result), Some(late)) = (&mut result, late) {
            result.diagnostics.push_str(&late);
        }
        let result =
            self.finish_files(ctx, &surface, epoch, &mut executor, result);
        self.returned(&surface, epoch, executor)?;
        self.reply(ctx, rd, &surface, epoch, encode(&result?))
    }

    fn queue_file(
        &self,
        surface: &Surface,
        pending: Pending,
    ) -> Result<Option<Pending>, Error> {
        let mut queues = self.pending.borrow_mut();
        let Some(queue) = queues.get_mut(surface) else {
            return Ok(Some(pending));
        };
        let held: usize = queue.iter().map(|file| file.text.len()).sum();
        if queue.len() >= MAX_PENDING_FILES
            || pending.text.len() > MAX_PENDING_BYTES.saturating_sub(held)
        {
            return Err(Error::NoSpace);
        }
        queue.push_back(pending);
        Ok(None)
    }

    fn file_result(
        &self,
        ctx: &dyn Calls,
        surface: &Surface,
        epoch: u64,
        executor: &mut exec::Executor,
        file: &Pending,
    ) -> Result<execution::LineResult, Error> {
        let _scope = self.scope.enter(file.environment.clone());
        let (report, mut result) = if file.load {
            executor.load(ctx, &file.path, &file.text, file.budget)?
        } else {
            executor.run(ctx, &file.path, &file.text, file.budget)?
        };
        if self.session_epoch(surface) != Some(epoch) {
            retire_stream(ctx, result.stream);
            return Err(Error::Stale);
        }
        if file.load && report.unit.is_some() {
            let installed = self.install(
                ctx,
                &file.path,
                &file.text,
                surface,
                &executor.session,
            );
            record_install(&mut result, &file.path, installed);
        }
        Ok(result)
    }

    fn finish_files(
        &self,
        ctx: &dyn Calls,
        surface: &Surface,
        epoch: u64,
        executor: &mut exec::Executor,
        result: Result<execution::LineResult, Error>,
    ) -> Result<execution::LineResult, Error> {
        finish_files(self, ctx, surface, epoch, executor, result)
    }

    fn install(
        &self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        surface: &Surface,
        session: &fipe::session::Session,
    ) -> Result<(), String> {
        let stem = exec::stem(path).map_err(|e| format!("{e:?}"))?;
        let mut exports = export::exports(session, path, stem, text)?;
        for export in &mut exports {
            export.surface = surface.clone();
        }
        let parent =
            cell::resolve(ctx, ROOT, "/self").map_err(|e| format!("{e:?}"))?;
        let root = ctx
            .register(DriverId(0), parent, Some(stem))
            .map_err(|e| format!("{e:?}"))?;
        let result = self.register_functions(ctx, root, exports);
        if result.is_err() {
            let _ = ctx.unregister(root);
            self.exports
                .borrow_mut()
                .retain(|rd, _| ops::info(ctx, *rd).is_ok());
            return result.map_err(|e| format!("{e:?}"));
        }
        self.roots.borrow_mut().insert(root, surface.clone());
        let path = format!("/self/{stem}");
        let mut paths = self.paths.borrow_mut();
        paths.push_str(&path);
        paths.push('\n');
        Ok(())
    }

    fn register_functions(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        exports: Vec<export::Export>,
    ) -> Result<(), Error> {
        ctx.report(root, Flags::CONTAINER, &[])?;
        for export in exports {
            let name =
                export.decl.api.rsplit('.').next().ok_or(Error::Invalid)?;
            let rd = ctx.register(DriverId(0), root, Some(name))?;
            ctx.report(
                rd,
                Flags::READ.union(Flags::CONTAINER),
                core::slice::from_ref(&export.decl),
            )?;
            self.exports.borrow_mut().insert(rd, export);
        }
        Ok(())
    }

    fn function(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let export = self
            .exports
            .borrow()
            .get(&rd)
            .cloned()
            .ok_or(Error::Unsupported)?;
        if method != 1 || api != export.decl.hash() {
            return Err(Error::Unsupported);
        }
        let budget =
            self.budget.borrow().parse().map_err(|_| Error::Invalid)?;
        let (executor, epoch) = self.take_executor(&export.surface)?;
        let output = executor.invoke(ctx, &export, input, budget);
        self.returned(&export.surface, epoch, executor)?;
        output
    }
}

fn drain_files(
    service: &Fipe,
    ctx: &dyn Calls,
    surface: &Surface,
    epoch: u64,
    executor: &mut exec::Executor,
    result: &mut execution::LineResult,
) {
    for _ in 0..MAX_PENDING_FILES {
        if service.session_epoch(surface) != Some(epoch) {
            return;
        }
        let next = service
            .pending
            .borrow_mut()
            .get_mut(surface)
            .and_then(VecDeque::pop_front);
        let Some(file) = next else { return };
        let next = service
            .file_result(ctx, surface, epoch, executor, &file)
            .unwrap_or_else(file_fault);
        if !merge_result(ctx, result, next) {
            return;
        }
    }
    if service.pending.borrow().get(surface).is_some_and(|q| !q.is_empty()) {
        result.fault = "queued file execution limit exceeded".into();
        result.tier = 2;
    }
}

const fn empty_result() -> execution::LineResult {
    execution::LineResult {
        runtime: Vec::new(),
        spans: Vec::new(),
        values: Vec::new(),
        output: Vec::new(),
        diagnostics: String::new(),
        fault: String::new(),
        tier: 0,
        stream: ROOT,
    }
}

fn file_fault(error: Error) -> execution::LineResult {
    execution::LineResult {
        fault: format!("queued file: {error:?}"),
        tier: 2,
        ..empty_result()
    }
}

fn record_install(
    result: &mut execution::LineResult,
    path: &str,
    installed: Result<(), String>,
) {
    if let Err(message) = installed {
        let _ = writeln!(result.diagnostics, "{path}: {message}");
        result.tier = 2;
    }
}

fn merge_result(
    ctx: &dyn Calls,
    result: &mut execution::LineResult,
    next: execution::LineResult,
) -> bool {
    if result.stream != ROOT && next.stream != ROOT {
        retire_stream(ctx, next.stream);
        result.fault = "a line can return only one stream".into();
        result.tier = 2;
        return false;
    }
    if next.stream != ROOT {
        result.stream = next.stream;
    }
    if result.values.len() + next.values.len() > exec::MAX_LOCATED_VALUES
        || result.output.len() + next.output.len() > exec::MAX_OUTPUT_BYTES
        || result.diagnostics.len() + next.diagnostics.len() > 1_048_576
        || result.fault.len() + next.fault.len() > 65_536
    {
        result.fault = "queued file output limit exceeded".into();
        result.tier = 2;
        return false;
    }
    result.values.extend(next.values);
    result.output.extend(next.output);
    result.diagnostics.push_str(&next.diagnostics);
    result.fault.push_str(&next.fault);
    result.tier = result.tier.max(next.tier);
    true
}

fn cancel_failed_stream(ctx: &dyn Calls, result: &mut execution::LineResult) {
    if result.tier != 0 && result.stream != ROOT {
        retire_stream(ctx, result.stream);
        result.stream = ROOT;
    }
}

fn retire_stream(ctx: &dyn Calls, rd: Rd) {
    if rd == ROOT {
        return;
    }
    if let Ok(handle) = ctx.open(rd, Rights::READ) {
        ops::shut(ctx, &[handle]);
    }
}

fn surface_home(ctx: &dyn Calls, path: &str) -> Result<(Rd, Surface), Error> {
    let home = cell::resolve(ctx, ROOT, path)?;
    let path = ops::where_is(ctx, home)?;
    // Other surfaces keep their path-scoped sessions across Plugin reloads.
    let rd = if path.starts_with("/self/dev/buffers/") { home } else { ROOT };
    Ok((home, Surface { rd, path }))
}

fn unregister_root(ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
    match ctx.unregister(root) {
        Err(Error::Gone) => Ok(()),
        result => result,
    }
}

fn finish_files(
    service: &Fipe,
    ctx: &dyn Calls,
    surface: &Surface,
    epoch: u64,
    executor: &mut exec::Executor,
    result: Result<execution::LineResult, Error>,
) -> Result<execution::LineResult, Error> {
    let result = result.and_then(|mut result| {
        if service.session_epoch(surface) != Some(epoch) {
            retire_stream(ctx, result.stream);
            return Err(Error::Stale);
        }
        drain_files(service, ctx, surface, epoch, executor, &mut result);
        cancel_failed_stream(ctx, &mut result);
        Ok(result)
    });
    if service.session_epoch(surface) == Some(epoch) {
        service.pending.borrow_mut().remove(surface);
    }
    result
}
fn startup_observed<T>(
    observer: Option<fn(&str, bool)>,
    phase: &str,
    work: impl FnOnce() -> T,
) -> T {
    let Some(observer) = observer else { return work() };
    observer(phase, true);
    let result = work();
    observer(phase, false);
    result
}

fn new_executor(
    surface: &str,
    cells: Rc<cell::Cells>,
    declarations: fipe::decl::Declarations,
    observer: Option<fn(&str, bool)>,
) -> Result<exec::Executor, Error> {
    match observer {
        Some(observer) => exec::Executor::new_observed(
            surface,
            cells,
            declarations,
            Some(observer),
        ),
        None => exec::Executor::new(surface, cells, declarations),
    }
}

type StartupObserver = fn(&str, bool);
