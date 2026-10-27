#![allow(unsafe_code)]
//! Hosted ownership behind the optional trusted native jobs capability.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::any::Any;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use reovim_host::{job, wake};
use reovim_kernel_interface::Error;

use crate::work::{JOBS_ABI, RvJobs, RvOwnedWork};
use crate::{RvModule, RvReply};

const JOBS: usize = 64;
const BYTES: u64 = 64 * 1024 * 1024;

struct Finalizer {
    stop: Option<unsafe extern "C" fn(*mut c_void)>,
    data: *mut c_void,
}

// SAFETY: a bound Module permits finalization on its last owner's thread,
// after every slot, job and cancellation call has ended. No execution
// context is stored here; this is the Module's private finalizer data.
unsafe impl Send for Finalizer {}
// SAFETY: the immutable descriptor is invoked only by Scope::drop.
unsafe impl Sync for Finalizer {}

pub struct Scope {
    state: Mutex<State>,
    closed: AtomicBool,
    bound: AtomicBool,
    finalizer: Finalizer,
    wake: Option<wake::Sender>,
    _keep: Arc<dyn Any + Send + Sync>,
}

#[derive(Default)]
struct State {
    next: u64,
    bytes: u64,
    records: BTreeMap<u64, Record>,
}

struct Record {
    task: Arc<Task>,
    job: Option<job::Job<RvReply>>,
    reply: Option<RvReply>,
}

struct Task {
    work: RvOwnedWork,
    _scope: Arc<Scope>,
    owned: AtomicBool,
    cancelled: AtomicBool,
}

// SAFETY: the native transfer contract makes data private to run, with
// concurrent access allowed only for its nonblocking cancellation signal.
// Arc leases prevent destruction during run/cancel and pin the Module.
unsafe impl Send for Task {}
// SAFETY: as above; run is admitted exactly once and transfer needs sole
// ownership after the worker has published its completion.
unsafe impl Sync for Task {}

impl Task {
    fn run(&self) -> RvReply {
        let Some(run) = self.work.run else {
            return RvReply::err(Error::Invalid);
        };
        // SAFETY: admission checked the owned descriptor's contract.
        unsafe { run(self.work.data) }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.signal();
    }

    fn signal(&self) {
        if !self.owned.load(Ordering::SeqCst)
            || !self.cancelled.load(Ordering::SeqCst)
        {
            return;
        }
        if let Some(cancel) = self.work.cancel {
            // SAFETY: this lease pins data through the atomic-only callback.
            unsafe { cancel(self.work.data) };
        }
    }

    fn transfer(self) -> RvOwnedWork {
        self.owned.store(false, Ordering::SeqCst);
        self.work
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        if !self.owned.load(Ordering::SeqCst) {
            return;
        }
        if let Some(drop) = self.work.drop {
            // SAFETY: the final lease excludes run and cancel callbacks.
            unsafe { drop(self.work.data) };
        }
    }
}

impl State {
    fn reserve(&mut self, task: Arc<Task>) -> Result<u64, Error> {
        if self.records.len() >= JOBS
            || task.work.bytes > BYTES.saturating_sub(self.bytes)
        {
            return Err(Error::NoSpace);
        }
        self.next = self.next.checked_add(1).ok_or(Error::NoSpace)?;
        self.bytes += task.work.bytes;
        self.records.insert(self.next, Record { task, job: None, reply: None });
        Ok(self.next)
    }

    fn remove(&mut self, id: u64) -> Result<Record, Error> {
        let record = self.records.remove(&id).ok_or(Error::Invalid)?;
        self.bytes -= record.task.work.bytes;
        Ok(record)
    }

    fn restore(&mut self, id: u64, record: Record) {
        self.bytes += record.task.work.bytes;
        self.records.insert(id, record);
    }
}

impl Record {
    fn ready(&mut self) -> Result<Option<RvReply>, Error> {
        if self.reply.is_none()
            && let Some(job) = &mut self.job
        {
            self.reply = job.poll().map_err(|_| Error::Invalid)?;
        }
        Ok(self.reply)
    }
}

impl Scope {
    pub(crate) fn new(
        module: &RvModule,
        keep: Arc<dyn Any + Send + Sync>,
        wake: Option<wake::Sender>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            closed: AtomicBool::new(false),
            bound: AtomicBool::new(false),
            finalizer: Finalizer { stop: module.stop, data: module.ctx },
            wake,
            _keep: keep,
        })
    }

    pub(crate) fn bound(&self) {
        self.bound.store(true, Ordering::Release);
    }

    pub(crate) fn table(self: &Arc<Self>) -> RvJobs {
        RvJobs {
            abi: JOBS_ABI,
            ctx: Arc::as_ptr(self).cast_mut().cast(),
            start: Some(start),
            poll: Some(poll),
            cancel: Some(cancel),
            release: Some(release),
        }
    }

    fn reserve(&self, task: Arc<Task>) -> Result<u64, Error> {
        let mut state = self.state.lock().map_err(|_| Error::Busy)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        state.reserve(task)
    }

    fn start(self: &Arc<Self>, work: RvOwnedWork) -> Result<u64, Error> {
        if work.run.is_none() || work.drop.is_none() {
            return Err(Error::Invalid);
        }
        let bytes = usize::try_from(work.bytes).map_err(|_| Error::NoSpace)?;
        let task = Arc::new(Task {
            work,
            _scope: self.clone(),
            owned: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        });
        let id = self.reserve(task.clone())?;
        let run = task.clone();
        let started =
            job::start_woken(bytes, self.wake.clone(), move || run.run());
        self.started(id, &task, started)
    }

    fn started(
        &self,
        id: u64,
        task: &Task,
        started: Result<job::Job<RvReply>, reovim_host::Error>,
    ) -> Result<u64, Error> {
        let job = match started {
            Ok(job) => job,
            Err(error) => return self.refused(id, error),
        };
        task.owned.store(true, Ordering::SeqCst);
        task.signal();
        self.published(id, job);
        Ok(id)
    }

    fn refused(
        &self,
        id: u64,
        error: reovim_host::Error,
    ) -> Result<u64, Error> {
        let record = self.state.lock().ok().and_then(|mut s| s.remove(id).ok());
        drop(record);
        match error {
            reovim_host::Error::Unsupported => Err(Error::Unsupported),
            _ => Err(Error::NoSpace),
        }
    }

    fn published(&self, id: u64, job: job::Job<RvReply>) {
        let Ok(mut state) = self.state.lock() else { return };
        if let Some(record) = state.records.get_mut(&id) {
            record.job = Some(job);
        }
    }

    fn poll(&self, id: u64) -> Result<(RvReply, RvOwnedWork), Error> {
        let mut state = self.state.lock().map_err(|_| Error::Busy)?;
        let result = polled(&mut state, id);
        drop(state);
        result
    }

    fn task(&self, id: u64) -> Result<Arc<Task>, Error> {
        let state = self.state.lock().map_err(|_| Error::Busy)?;
        Ok(state.records.get(&id).ok_or(Error::Invalid)?.task.clone())
    }

    fn release(&self, id: u64) -> Result<(), Error> {
        let record = self.state.lock().map_err(|_| Error::Busy)?.remove(id)?;
        record.task.cancel();
        drop(record);
        Ok(())
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let records = self.state.lock().ok().map(|mut state| {
            state.bytes = 0;
            core::mem::take(&mut state.records)
        });
        for record in records.into_iter().flat_map(BTreeMap::into_values) {
            record.task.cancel();
        }
    }
}

fn transferred(record: Record) -> Result<RvOwnedWork, Record> {
    let Record { task, job, reply } = record;
    match Arc::try_unwrap(task) {
        Ok(task) => Ok(task.transfer()),
        Err(task) => Err(Record { task, job, reply }),
    }
}

fn polled(state: &mut State, id: u64) -> Result<(RvReply, RvOwnedWork), Error> {
    let mut record = state.remove(id)?;
    let ready = record.ready();
    if ready == Ok(None) {
        state.restore(id, record);
        return Ok((RvReply::pending(id), RvOwnedWork::NONE));
    }
    let reply = ready
        .unwrap_or(Some(RvReply::err(Error::Invalid)))
        .ok_or(Error::Invalid)?;
    match transferred(record) {
        Ok(work) => Ok((reply, work)),
        Err(record) => {
            state.restore(id, record);
            Ok((RvReply::pending(id), RvOwnedWork::NONE))
        }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.close();
        if self.bound.load(Ordering::Acquire)
            && let Some(stop) = self.finalizer.stop
        {
            // SAFETY: owner closure broke registry leases; every other
            // slot/job/cancel lease has ended before this final drop.
            unsafe { stop(self.finalizer.data) };
        }
    }
}

pub struct Owner(pub Arc<Scope>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close();
    }
}

unsafe fn scope<'a>(ctx: *mut c_void) -> &'a Scope {
    // SAFETY: the trusted binding is held by a live owner or work lease.
    unsafe { &*ctx.cast::<Scope>() }
}

unsafe extern "C" fn start(
    ctx: *mut c_void,
    work: *const RvOwnedWork,
) -> RvReply {
    // SAFETY: pointers follow the trusted native binding contract.
    let scope = unsafe { scope(ctx) };
    if scope.closed.load(Ordering::Acquire) {
        return RvReply::err(Error::Closed);
    }
    let Some(work) = (unsafe { work.as_ref() }) else {
        return RvReply::err(Error::Invalid);
    };
    // SAFETY: a live caller holds a strong lease for this binding.
    unsafe { Arc::increment_strong_count(core::ptr::from_ref(scope)) };
    // SAFETY: consumes exactly that newly acquired strong lease.
    let scope = unsafe { Arc::from_raw(core::ptr::from_ref(scope)) };
    answer(scope.start(*work))
}

unsafe extern "C" fn poll(
    ctx: *mut c_void,
    id: u64,
    out: *mut RvOwnedWork,
) -> RvReply {
    if out.is_null() {
        return RvReply::err(Error::Invalid);
    }
    // SAFETY: out is writable for this call, including on refusal.
    unsafe { *out = RvOwnedWork::NONE };
    // SAFETY: pointers follow the trusted native binding contract.
    let scope = unsafe { scope(ctx) };
    match scope.poll(id) {
        Ok((reply, work)) => {
            // SAFETY: out is writable for this call.
            unsafe { *out = work };
            reply
        }
        Err(error) => RvReply::err(error),
    }
}

unsafe extern "C" fn cancel(ctx: *mut c_void, id: u64) -> RvReply {
    // SAFETY: the trusted native binding is alive for this call.
    let result = unsafe { scope(ctx) }.task(id).map(|task| task.cancel());
    answer(result.map(|()| 0))
}

unsafe extern "C" fn release(ctx: *mut c_void, id: u64) -> RvReply {
    // SAFETY: the trusted native binding is alive for this call.
    answer(unsafe { scope(ctx) }.release(id).map(|()| 0))
}

fn answer(result: Result<u64, Error>) -> RvReply {
    result.map_or_else(RvReply::err, RvReply::ok)
}

#[cfg(test)]
mod tests;
