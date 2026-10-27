//! The Client's typed door to owned, composition-bound host work.
//!
//! Plugins use client.jobs/client.job through Calls; assembly binds
//! [`Start`] once. No backend means Unsupported, never inline execution.

use alloc::{boxed::Box, collections::BTreeMap, vec::Vec};
use core::cell::{Cell, OnceCell, RefCell};

use reovim_client_api::{job, jobs};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Kind, ModuleId, Rd, Reply,
    Rights,
};

/// A hosted completion that is safe to abandon without waiting.
///
/// ```
/// use reovim_client::jobs::Work;
/// fn collect(work: &mut dyn Work) { let _ready = work.poll(); }
/// ```
pub trait Work {
    /// Collect completion without waiting; bounded transport may be pumped.
    ///
    /// See the trait's example. None means still running.
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>>;
}

/// The composition's producer lookup and job admission function.
///
/// ```
/// let unsupported: reovim_client::jobs::Start =
///     Box::new(|_, _| Err(reovim_client::Error::Unsupported));
/// ```
pub type Start = Box<dyn Fn(&str, Vec<u8>) -> Result<Box<dyn Work>, Error>>;

pub(crate) struct Running {
    work: Box<dyn Work>,
    status: job::Status,
    clipboard: bool,
    warned: bool,
}

#[derive(Default)]
pub(crate) struct Jobs {
    home: OnceCell<Rd>,
    clipboard: RefCell<Option<crate::Clip>>,
    module: Cell<Option<ModuleId>>,
    legacy_read: Cell<Option<Rd>>,
    clipboard_cursor: Cell<usize>,
    legacy_writes: RefCell<Vec<Rd>>,
    start: RefCell<Option<Start>>,
    running: RefCell<BTreeMap<Rd, Running>>,
}

impl Jobs {
    pub(crate) fn bind(&self, start: Start) -> Result<(), Error> {
        let mut slot = self.start.borrow_mut();
        if slot.is_some() {
            return Err(Error::Invalid);
        }
        *slot = Some(start);
        Ok(())
    }

    pub(crate) fn install(
        &self,
        ctx: &dyn Calls,
        home: Rd,
    ) -> Result<(), Error> {
        let rd = ctx.register(DriverId(2), home, Some("jobs"))?;
        ctx.report(rd, Flags::WRITE.union(Flags::CONTAINER), &[jobs::decl()])?;
        self.home.set(rd).map_err(|_| Error::Invalid)
    }

    fn polled(&self, rd: Rd) -> Result<(job::Status, bool), Error> {
        let mut state = self.running.borrow_mut();
        let running = state.get_mut(&rd).ok_or(Error::Gone)?;
        if running.status.done {
            return Ok((running.status.clone(), false));
        }
        let Some(result) = running.work.poll() else {
            return Ok((running.status.clone(), false));
        };
        running.status = status(result);
        let status = running.status.clone();
        drop(state);
        Ok((status, true))
    }
}

impl jobs::Api for Jobs {
    fn start(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: jobs::Request,
    ) -> Result<Rd, Error> {
        if self.running.borrow().len() >= 64 {
            return Err(Error::NoSpace);
        }
        let work = self.start.borrow().as_ref().ok_or(Error::Unsupported)?(
            &request.producer,
            request.input,
        )?;
        self.record(ctx, work, false)
    }
}

impl Jobs {
    fn record(
        &self,
        ctx: &dyn Calls,
        work: Box<dyn Work>,
        clipboard: bool,
    ) -> Result<Rd, Error> {
        if self.running.borrow().len() >= 64 {
            return Err(Error::NoSpace);
        }
        let home = *self.home.get().ok_or(Error::Gone)?;
        let rd = ctx.register(DriverId(2), home, None)?;
        if let Err(error) = ctx.report(rd, Flags::READ, &[job::decl()]) {
            let _ = ctx.unregister(rd);
            return Err(error);
        }
        self.running.borrow_mut().insert(
            rd,
            Running {
                work,
                clipboard,
                warned: false,
                status: job::Status {
                    done: false,
                    error: alloc::string::String::new(),
                    output: Vec::new(),
                },
            },
        );
        Ok(rd)
    }
}

impl job::Api for Jobs {
    fn poll(&self, ctx: &dyn Calls, rd: Rd) -> Result<job::Status, Error> {
        let (status, changed) = self.polled(rd)?;
        if changed {
            ctx.changed(rd, Kind::Modify)?;
        }
        if status.done {
            self.warn(ctx, rd, &status.error);
        }
        Ok(status)
    }
}

fn status(result: Result<Vec<u8>, Error>) -> job::Status {
    let result = result.and_then(|bytes| {
        if bytes.len() > 1 << 20 {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    });
    match result {
        Ok(output) => job::Status {
            done: true,
            error: alloc::string::String::new(),
            output,
        },
        Err(error) => job::Status {
            done: true,
            error: crate::fault::word(error).into(),
            output: Vec::new(),
        },
    }
}

impl Driver for Jobs {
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
        let result = if api == jobs::hash() {
            jobs::dispatch(self, ctx, Rd(h), method, input)
        } else if api == job::hash() {
            job::dispatch(self, ctx, Rd(h), method, input)
        } else {
            Err(Error::Unsupported)
        };
        result.into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        if self.running.borrow_mut().remove(&Rd(h)).is_some() {
            return ctx.unregister(Rd(h)).into();
        }
        Reply::ok(())
    }
}

mod clipboard;
