#![no_std]
#![forbid(unsafe_code)]
//! The Client's Fipe executor, independent of display regions.

extern crate alloc;

mod commands;
mod exec;
mod export;
mod scope;
mod value;
mod write;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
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
    let service = Rc::new(Loaded::default());
    Booted { module: service.clone(), drivers: alloc::vec![service] }
}

#[derive(Default)]
struct Loaded {
    budget_rd: OnceCell<Rd>,
    scope: scope::Scope,
    budget: RefCell<String>,
    paths_rd: OnceCell<Rd>,
    paths: RefCell<String>,
    executors: RefCell<BTreeMap<String, Option<exec::Executor>>>,
    exports: RefCell<BTreeMap<Rd, export::Export>>,
    cells: cell::Cells,
}

impl Module for Loaded {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let exec = ctx.register(DriverId(0), home, Some("exec"))?;
        ctx.report(
            exec,
            Flags::WRITE.union(Flags::CONTAINER),
            &[execution::decl()],
        )?;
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

impl Driver for Loaded {
    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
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
        if api == execution::hash() {
            return execution::dispatch(self, ctx, Rd(rd), method, input)
                .into();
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
        if self.budget_rd.get() == Some(&Rd(rd)) {
            return Reply::ok(part(self.budget.borrow().as_bytes(), at, len));
        }
        if self.paths_rd.get() == Some(&Rd(rd)) {
            return Reply::ok(part(self.paths.borrow().as_bytes(), at, len));
        }
        self.cells.read(ctx, Rd(rd), at, len).into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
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
        self.cells.close(ctx, Rd(rd)).into()
    }
}

impl reovim_sdk::env::env::Api for Loaded {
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

impl execution::Api for Loaded {
    fn metadata(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        surface: String,
    ) -> Result<Rd, Error> {
        let (_, surface) = surface_home(ctx, &surface)?;
        let executor = self.take_executor(&surface)?;
        let metadata = execution::Metadata { commands: executor.metadata() };
        self.executors.borrow_mut().insert(surface, Some(executor));
        self.cells.open(ctx, DriverId(0), rd, encode(&metadata))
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
        let mut executor = self.take_executor(&surface)?;
        let result = executor.line(ctx, &surface, &input.text, budget);
        self.executors.borrow_mut().insert(surface, Some(executor));
        self.cells.open(ctx, DriverId(0), rd, encode(&result?))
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

impl Loaded {
    fn take_executor(&self, surface: &str) -> Result<exec::Executor, Error> {
        let mut executors = self.executors.borrow_mut();
        if !executors.contains_key(surface) {
            let mut executor = exec::Executor::new(surface)?;
            executor.scope = self.scope.clone();
            executors.insert(surface.into(), Some(executor));
        }
        let mut executor = executors
            .get_mut(surface)
            .and_then(Option::take)
            .ok_or(Error::Busy)?;
        executor.loaded = self
            .exports
            .borrow()
            .values()
            .filter(|export| export.surface == surface)
            .map(export::Export::command)
            .collect();
        Ok(executor)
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
        let path = path.as_str();
        let text = exec::read(ctx, path)?;
        let budget =
            self.budget.borrow().parse().map_err(|_| Error::Invalid)?;
        let mut executor = self.take_executor(&surface)?;
        let result = if load {
            executor.load(ctx, path, &text, budget)
        } else {
            executor.run(ctx, path, &text, budget)
        };
        let session = load.then(|| executor.session.clone());
        self.executors.borrow_mut().insert(surface.clone(), Some(executor));
        let (report, mut output) = result?;
        let installed = if load && report.unit.is_some() {
            self.install(
                ctx,
                path,
                &text,
                &surface,
                &session.ok_or(Error::Invalid)?,
            )
        } else {
            Ok(())
        };
        if let Err(message) = installed {
            let _ = writeln!(output, "{path}: {message}");
        }
        self.cells.open(ctx, DriverId(0), rd, output.into_bytes())
    }

    fn install(
        &self,
        ctx: &dyn Calls,
        path: &str,
        text: &str,
        surface: &str,
        session: &fipe::session::Session,
    ) -> Result<(), String> {
        let stem = exec::stem(path).map_err(|e| format!("{e:?}"))?;
        let mut exports = export::exports(session, path, stem, text)?;
        for export in &mut exports {
            export.surface = surface.into();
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
        if method > 1 || api != export.decl.hash() {
            return Err(Error::Unsupported);
        }
        let budget =
            self.budget.borrow().parse().map_err(|_| Error::Invalid)?;
        let executor = self.take_executor(&export.surface)?;
        let output = executor.invoke(ctx, &export, input, budget, method == 1);
        self.executors.borrow_mut().insert(export.surface, Some(executor));
        let output = output?;
        if method == 1 {
            return Ok(output);
        }
        let cell = self.cells.open(ctx, DriverId(0), rd, output)?;
        Ok(encode(&cell))
    }
}

fn surface_home(ctx: &dyn Calls, path: &str) -> Result<(Rd, String), Error> {
    let home = cell::resolve(ctx, ROOT, path)?;
    Ok((home, ops::where_is(ctx, home)?))
}
