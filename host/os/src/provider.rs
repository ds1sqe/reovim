//! Hosted provider execution. All queues are bounded; no Kernel is moved.

use alloc::boxed::Box;
use core::task::Waker;
use reovim_kernel_interface::execution::{
    Affinity, ExecutionEvent, ExecutionOps, Invocation, ProviderWork,
    ServiceFault, SharedBooted, invoke,
};
use reovim_kernel_interface::{Booted, Calls, DriverId, Error, Op, Out, Reply};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
mod port;
use port::Port;

use reovim_kernel_interface::execution::{
    MAX_EXECUTION_CONTROLS as CONTROL, MAX_EXECUTION_DESCENDANTS as NESTED,
    MAX_EXECUTION_RECORDS as RECORDS, MAX_EXECUTION_ROOTS as ROOTS,
};
const BYTES: usize = 64 * 1024 * 1024;
const MAX_PAYLOAD: usize = 16 * 1024 * 1024;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone, Copy)]
enum Class {
    Root,
    Nested,
    Control,
}

struct Charge {
    class: Class,
    bytes: usize,
}

struct Queue {
    work: VecDeque<Invocation>,
    live: BTreeMap<u64, Charge>,
    active: BTreeMap<u64, u64>,
    bytes: usize,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: SyncSender<()>,
    events: SyncSender<ExecutionEvent>,
    lost: AtomicBool,
    shutdown: AtomicBool,
    running: AtomicUsize,
    started: AtomicBool,
    notifier: OnceLock<Waker>,
}

struct Endpoint {
    affinity: Affinity,
    shared: Arc<Shared>,
    events: Mutex<Receiver<ExecutionEvent>>,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        let _ = self.shared.wake.try_send(());
    }
}

impl Shared {
    fn notify(&self) {
        if let Some(waker) = self.notifier.get() {
            waker.wake_by_ref();
        }
    }

    fn publish(&self, event: ExecutionEvent) -> Result<(), Error> {
        self.events.try_send(event).map_err(|_| Error::Closed)?;
        self.notify();
        Ok(())
    }
}

impl ExecutionOps for Endpoint {
    fn set_waker(&self, waker: Waker) {
        let _ = self.shared.notifier.set(waker);
        self.shared.notify();
    }

    fn affinity(&self) -> Affinity {
        self.affinity
    }

    fn try_submit(&self, invocation: Invocation) -> Result<bool, Error> {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        if self.shared.lost.load(Ordering::Acquire)
            && !cleanup(&invocation.work)
        {
            return Err(Error::Closed);
        }
        let Ok(mut queue) = self.shared.queue.try_lock() else {
            self.shared.notify();
            return Ok(false);
        };
        if self.shared.shutdown.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        let bytes = reserved_bytes(&invocation.work)?;
        if bytes > BYTES.saturating_sub(queue.bytes) {
            return Err(Error::NoSpace);
        }
        let class = classify(&queue, &invocation);
        let limit = match class {
            Class::Root => ROOTS,
            Class::Nested => NESTED,
            Class::Control => CONTROL,
        };
        let count =
            queue.live.values().filter(|c| same(c.class, class)).count();
        if count >= limit || queue.live.contains_key(&invocation.id) {
            return Err(Error::Busy);
        }
        let charge = Charge { class, bytes };
        queue.bytes += bytes;
        queue.live.insert(invocation.id, charge);
        queue.work.push_back(invocation);
        drop(queue);
        let _ = self.shared.wake.try_send(());
        Ok(true)
    }

    fn try_next(&self) -> Option<ExecutionEvent> {
        let Ok(mut queue) = self.shared.queue.try_lock() else {
            self.shared.notify();
            return None;
        };
        let Ok(events) = self.events.try_lock() else {
            drop(queue);
            self.shared.notify();
            return None;
        };
        let event = events.try_recv().ok()?;
        if let ExecutionEvent::Finished { invocation, .. } = &event {
            let bytes = queue.live.remove(invocation).map_or(0, |c| c.bytes);
            queue.bytes -= bytes;
        }
        drop(queue);
        drop(events);
        self.shared.notify();
        Some(event)
    }
}

const fn cleanup(work: &ProviderWork) -> bool {
    matches!(
        work,
        ProviderWork::Stop
            | ProviderWork::Slot {
                op: Op::Close { .. } | Op::Watch { on: false, .. },
                ..
            }
    )
}

const fn same(a: Class, b: Class) -> bool {
    matches!(
        (a, b),
        (Class::Root, Class::Root)
            | (Class::Nested, Class::Nested)
            | (Class::Control, Class::Control)
    )
}

fn classify(queue: &Queue, invocation: &Invocation) -> Class {
    if matches!(
        invocation.work,
        ProviderWork::Start(_)
            | ProviderWork::Stop
            | ProviderWork::Slot {
                op: Op::Close { .. } | Op::Watch { .. },
                ..
            }
    ) {
        return Class::Control;
    }
    if queue.active.values().any(|chain| *chain == invocation.chain) {
        Class::Nested
    } else {
        Class::Root
    }
}

const fn reserved_bytes(work: &ProviderWork) -> Result<usize, Error> {
    match work {
        ProviderWork::Slot {
            op: Op::Watch { .. } | Op::Close { .. }, ..
        }
        | ProviderWork::Start(_)
        | ProviderWork::Stop => Ok(0),
        ProviderWork::Slot { op, .. } => operation_bytes(op),
    }
}

const fn operation_bytes(op: &Op) -> Result<usize, Error> {
    let input = match op {
        Op::Write { bytes, .. } => bytes.len(),
        Op::Call { input, .. } => input.len(),
        Op::Lookup { name, .. } => name.len(),
        _ => 0,
    };
    let output = match op {
        Op::Read { len, .. } => *len as usize,
        Op::Call { .. } => MAX_PAYLOAD,
        _ => 8,
    };
    if input > MAX_PAYLOAD || output > MAX_PAYLOAD {
        return Err(Error::NoSpace);
    }
    Ok(input + output)
}

enum Factory {
    Owner(Box<dyn FnOnce() -> Booted + Send>),
    Parallel(Box<dyn FnOnce() -> SharedBooted + Send>),
}

enum Provider {
    Owner(Booted),
    Parallel(Arc<SharedBooted>),
}

/// Construct/start/serve/stop local Rc objects on one owner thread.
///
/// ```no_run
/// # fn example(factory: impl FnOnce() ->
/// # reovim_kernel_interface::Booted + Send + 'static) {
/// let _endpoint = reovim_host::provider::owner(factory);
/// # }
/// ```
/// Two root slots may be admitted; one blocked slot holds that owner.
/// At most 192 control and 16 descendant records have separate admission.
/// Each payload is capped at 16 MiB; 64 MiB reserves inputs and results.
/// Dropping the endpoint never joins its owner. Native libraries providing
/// any factory/Module/Driver code must outlive the owner thread and its slots;
/// retaining the endpoint alone is not a library-unload acknowledgement.
/// # Errors
/// `NoSpace` if the owner thread cannot start; the factory is not run.
pub fn owner(
    factory: impl FnOnce() -> Booted + Send + 'static,
) -> Result<Arc<dyn ExecutionOps>, Error> {
    start(Factory::Owner(Box::new(factory)))
}

/// Construct a thread-capable provider on its lifecycle owner.
///
/// See [`owner`]; this variant accepts a factory returning [`SharedBooted`].
/// Two root slots run independently; same-chain descendants borrow a waiting
/// worker. No existing Rc or `RefCell` provider is asserted thread-safe.
/// # Errors
/// `NoSpace` if the lifecycle owner cannot start; the factory is not run.
pub fn parallel(
    factory: impl FnOnce() -> SharedBooted + Send + 'static,
) -> Result<Arc<dyn ExecutionOps>, Error> {
    start(Factory::Parallel(Box::new(factory)))
}

fn start(factory: Factory) -> Result<Arc<dyn ExecutionOps>, Error> {
    let affinity = match &factory {
        Factory::Owner(_) => Affinity::Owner,
        Factory::Parallel(_) => Affinity::Parallel,
    };
    let (endpoint, notices) = endpoint(affinity);
    let worker = endpoint.shared.clone();
    thread::Builder::new()
        .name("reovim-provider".into())
        .spawn(move || owned_loop(factory, &worker, &notices))
        .map_err(|_| Error::NoSpace)?;
    Ok(Arc::new(endpoint))
}

/// An endpoint and what wakes its worker, which does not run yet.
fn endpoint(affinity: Affinity) -> (Endpoint, Receiver<()>) {
    let (events, receiver) = sync_channel(RECORDS * 2);
    let queue = Queue {
        work: VecDeque::with_capacity(RECORDS),
        live: BTreeMap::new(),
        active: BTreeMap::new(),
        bytes: 0,
    };
    let (notifier, notices) = sync_channel(1);
    let shared = Arc::new(Shared {
        queue: Mutex::new(queue),
        wake: notifier,
        events,
        lost: AtomicBool::new(false),
        shutdown: AtomicBool::new(false),
        running: AtomicUsize::new(0),
        started: AtomicBool::new(false),
        notifier: OnceLock::new(),
    });
    (Endpoint { affinity, shared, events: Mutex::new(receiver) }, notices)
}

fn constructed(factory: Factory) -> Provider {
    match factory {
        Factory::Owner(make) => Provider::Owner(make()),
        Factory::Parallel(make) => Provider::Parallel(Arc::new(make())),
    }
}

fn owned_loop(factory: Factory, shared: &Arc<Shared>, notices: &Receiver<()>) {
    let Some(start) = next_root(shared, notices) else { return };
    let Ok(provider) =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            constructed(factory)
        }))
    else {
        factory_failed(shared, start.id);
        return;
    };
    dispatch(&provider, shared, start);
    while let Some(invocation) = next_root(shared, notices) {
        if matches!(invocation.work, ProviderWork::Stop) {
            finalize(provider, shared, &invocation);
            return;
        }
        dispatch(&provider, shared, invocation);
    }
    if shared.started.load(Ordering::Acquire) {
        stop_provider(&provider);
    }
}

fn finalize(provider: Provider, shared: &Arc<Shared>, invocation: &Invocation) {
    let result = execute(&provider, shared, invocation);
    let dropped =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(provider);
        }));
    let result =
        if dropped.is_ok() { result } else { Err(ServiceFault::ExecutionLost) };
    finish(shared, invocation.id, result);
}

fn factory_failed(shared: &Shared, first: u64) {
    let mut queue = lock(&shared.queue);
    shared.shutdown.store(true, Ordering::Release);
    let work = core::mem::take(&mut queue.work);
    drop(queue);
    finish(shared, first, Err(ServiceFault::ExecutionLost));
    for invocation in work {
        finish(shared, invocation.id, Err(ServiceFault::ExecutionLost));
    }
}

fn stop_provider(provider: &Provider) {
    let _ =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || match provider {
                Provider::Owner(b) => b.module.stop(),
                Provider::Parallel(b) => b.module.stop(),
            },
        ));
}

fn next_root(shared: &Shared, notices: &Receiver<()>) -> Option<Invocation> {
    loop {
        let mut queue = lock(&shared.queue);
        if shared.shutdown.load(Ordering::Acquire) {
            queue.work.clear();
            drop(queue);
            retired(shared, notices);
            return None;
        }
        let root = queue.work.iter().position(|i| {
            !queue
                .live
                .get(&i.id)
                .is_some_and(|c| matches!(c.class, Class::Nested))
                || !queue.active.values().any(|chain| *chain == i.chain)
        });
        if let Some(at) = root {
            return queue.work.remove(at);
        }
        drop(queue);
        if notices.recv().is_err() {
            return None;
        }
    }
}

fn retired(shared: &Shared, notices: &Receiver<()>) {
    while shared.running.load(Ordering::Acquire) != 0 {
        if notices.recv().is_err() {
            return;
        }
    }
}

fn dispatch(provider: &Provider, shared: &Arc<Shared>, invocation: Invocation) {
    if let Provider::Parallel(provider) = provider
        && matches!(
            invocation.work,
            ProviderWork::Slot {
                op: Op::Lookup { .. }
                    | Op::Open { .. }
                    | Op::Read { .. }
                    | Op::Write { .. }
                    | Op::Call { .. },
                ..
            }
        )
    {
        let (provider, shared) = (provider.clone(), shared.clone());
        let id = invocation.id;
        let failure = shared.clone();
        shared.running.fetch_add(1, Ordering::AcqRel);
        if thread::Builder::new()
            .name("reovim-slot".into())
            .spawn(move || run_shared(provider, &shared, &invocation))
            .is_err()
        {
            failure.running.fetch_sub(1, Ordering::AcqRel);
            let _ = failure.wake.try_send(());
            finish(&failure, id, Ok(Reply::err(Error::NoSpace)));
        }
        return;
    }
    run(provider, shared, &invocation);
}

fn run(provider: &Provider, shared: &Arc<Shared>, invocation: &Invocation) {
    lock(&shared.queue).active.insert(invocation.id, invocation.chain);
    let result = execute(provider, shared, invocation);
    lock(&shared.queue).active.remove(&invocation.id);
    finish(shared, invocation.id, result);
}

fn execute(
    provider: &Provider,
    shared: &Arc<Shared>,
    invocation: &Invocation,
) -> Result<Reply<Out>, ServiceFault> {
    let ctx = Port::new(shared, provider, invocation);
    let permit = ctx.enter();
    if permit != Reply::ok(Out::Unit) {
        return Ok(permit);
    }
    if matches!(invocation.work, ProviderWork::Stop)
        && !shared.started.load(Ordering::Acquire)
    {
        return Ok(Reply::ok(Out::Unit));
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        entry(provider, &ctx, invocation.work.clone())
    }))
    .map_err(|_| {
        shared.lost.store(true, Ordering::Release);
        ServiceFault::ExecutionLost
    });
    if matches!(invocation.work, ProviderWork::Start(_))
        && matches!(result, Ok(Reply::Ready(Ok(Out::Unit))))
    {
        shared.started.store(true, Ordering::Release);
    }
    if !valid_result(&result, &invocation.work) {
        shared.lost.store(true, Ordering::Release);
        return Err(ServiceFault::ExecutionLost);
    }
    result
}

const fn valid_result(
    result: &Result<Reply<Out>, ServiceFault>,
    work: &ProviderWork,
) -> bool {
    let Ok(Reply::Ready(Ok(Out::Bytes(bytes)))) = result else { return true };
    let limit = match work {
        ProviderWork::Slot { op: Op::Read { len, .. }, .. } => *len as usize,
        _ => MAX_PAYLOAD,
    };
    bytes.len() <= limit && bytes.len() <= MAX_PAYLOAD
}

fn run_shared(
    provider: Arc<SharedBooted>,
    shared: &Arc<Shared>,
    invocation: &Invocation,
) {
    let provider = Provider::Parallel(provider);
    lock(&shared.queue).active.insert(invocation.id, invocation.chain);
    let result = execute(&provider, shared, invocation);
    lock(&shared.queue).active.remove(&invocation.id);
    // Owner keeps the last provider reference until this lease is released.
    drop(provider);
    shared.running.fetch_sub(1, Ordering::AcqRel);
    let _ = shared.wake.try_send(());
    finish(shared, invocation.id, result);
}

fn entry(
    provider: &Provider,
    ctx: &dyn Calls,
    work: ProviderWork,
) -> Reply<Out> {
    let module: &dyn reovim_kernel_interface::Module = match provider {
        Provider::Owner(booted) => &*booted.module,
        Provider::Parallel(booted) => &*booted.module,
    };
    match work {
        ProviderWork::Start(home) => {
            module.start(ctx, home).map(|()| Out::Unit).into()
        }
        ProviderWork::Stop => {
            module.stop();
            Reply::ok(Out::Unit)
        }
        ProviderWork::Slot { driver, op } => slot(provider, ctx, driver, op),
    }
}

fn slot(
    provider: &Provider,
    ctx: &dyn Calls,
    id: DriverId,
    op: Op,
) -> Reply<Out> {
    let driver: Option<&dyn reovim_kernel_interface::Driver> = match provider {
        Provider::Owner(b) => b.drivers.get(id.0 as usize).map(|d| &**d),
        Provider::Parallel(b) => b
            .drivers
            .get(id.0 as usize)
            .map(|d| &**d as &dyn reovim_kernel_interface::Driver),
    };
    driver.map_or_else(|| Reply::err(Error::Invalid), |d| invoke(d, ctx, op))
}

fn finish(
    shared: &Shared,
    invocation: u64,
    result: Result<Reply<Out>, ServiceFault>,
) {
    let event = ExecutionEvent::Finished {
        invocation,
        result,
        queued_at: crate::clock::now(),
    };
    // Admission reserves a terminal cell independently of the Calls cell.
    let _ = shared.publish(event);
}

#[cfg(test)]
mod tests;
