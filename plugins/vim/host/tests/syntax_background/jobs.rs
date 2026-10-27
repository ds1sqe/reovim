#![allow(unsafe_code)]
//! Hold actual native work inside the production shared Host executor.
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use reovim_kernel_abi::RvReply;
use reovim_kernel_abi::work::{BindJobs, RvJobs, RvOwnedWork};

static INNER: OnceLock<Bound> = OnceLock::new();
static BINDER: OnceLock<BindJobs> = OnceLock::new();
static ARMED: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicUsize = AtomicUsize::new(0);
static FINISHED: AtomicUsize = AtomicUsize::new(0);
struct Bound {
    start: unsafe extern "C" fn(*mut c_void, *const RvOwnedWork) -> RvReply,
    poll: unsafe extern "C" fn(*mut c_void, u64, *mut RvOwnedWork) -> RvReply,
}

struct Held {
    work: RvOwnedWork,
}

pub fn arm() {
    OPEN.store(false, Ordering::SeqCst);
    STARTED.store(0, Ordering::SeqCst);
    FINISHED.store(0, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
}

pub fn release() {
    OPEN.store(true, Ordering::SeqCst);
}

pub fn held() -> bool {
    STARTED.load(Ordering::SeqCst) == 1 && FINISHED.load(Ordering::SeqCst) == 0
}

pub fn wait_held() {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !held() {
        assert!(Instant::now() < deadline, "native job did not reach gate");
        std::thread::yield_now();
    }
}

pub fn binder(real: BindJobs) -> BindJobs {
    assert!(BINDER.set(real).is_ok());
    bind
}

unsafe extern "C" fn bind(table: *const RvJobs) -> RvReply {
    // SAFETY: the native loader hands a valid table for this call.
    let table = unsafe { table.read() };
    let wrapped = RvJobs {
        abi: table.abi,
        ctx: table.ctx,
        start: Some(start),
        poll: Some(poll),
        cancel: table.cancel,
        release: table.release,
    };
    assert!(
        INNER
            .set(Bound {
                start: table.start.unwrap(),
                poll: table.poll.unwrap(),
            })
            .is_ok()
    );
    // SAFETY: the real binder copies the table, as in production.
    unsafe { BINDER.get().unwrap()(&raw const wrapped) }
}

unsafe extern "C" fn start(
    ctx: *mut c_void,
    work: *const RvOwnedWork,
) -> RvReply {
    let inner = INNER.get().unwrap();
    if !ARMED.swap(false, Ordering::SeqCst) {
        // SAFETY: pass through unchanged, with the original binding.
        return unsafe { (inner.start)(ctx, work) };
    }
    // SAFETY: a valid borrowed descriptor belongs to the start caller.
    let work = unsafe { work.read() };
    let held = Box::into_raw(Box::new(Held { work }));
    let wrapped = RvOwnedWork {
        data: held.cast(),
        bytes: work.bytes,
        run: Some(run),
        cancel: Some(cancel),
        drop: Some(destroy),
    };
    // SAFETY: wrapper obeys the same transfer/cancellation contract.
    let reply = unsafe { (inner.start)(ctx, &raw const wrapped) };
    if reply.status != 0 {
        // SAFETY: refusal retained ownership; do not drop original data.
        drop(unsafe { Box::from_raw(held) });
    }
    reply
}

unsafe extern "C" fn run(data: *mut c_void) -> RvReply {
    // SAFETY: shared Host executor owns the wrapper until transfer.
    let held = unsafe { &*data.cast::<Held>() };
    STARTED.fetch_add(1, Ordering::SeqCst);
    while !OPEN.load(Ordering::SeqCst) {
        std::thread::park_timeout(Duration::from_millis(1));
    }
    // SAFETY: the original descriptor's execution contract still holds.
    let reply = unsafe { held.work.run.unwrap()(held.work.data) };
    FINISHED.fetch_add(1, Ordering::SeqCst);
    reply
}

unsafe extern "C" fn cancel(data: *mut c_void) {
    // SAFETY: cancellation owns a lease and touches atomic wrapper state.
    let held = unsafe { &*data.cast::<Held>() };
    if let Some(cancel) = held.work.cancel {
        // SAFETY: the original concurrent cancellation contract holds.
        unsafe { cancel(held.work.data) };
    }
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    // SAFETY: final Host lease owns both wrapper and original capsule.
    let held = unsafe { Box::from_raw(data.cast::<Held>()) };
    unsafe { held.work.drop.unwrap()(held.work.data) };
}

unsafe extern "C" fn poll(
    ctx: *mut c_void,
    id: u64,
    out: *mut RvOwnedWork,
) -> RvReply {
    let inner = INNER.get().unwrap();
    // SAFETY: forwards the binding's writable descriptor and identity.
    let reply = unsafe { (inner.poll)(ctx, id, out) };
    // SAFETY: the forwarded poll initialized out before returning.
    let work = unsafe { &mut *out };
    if work.run.is_some_and(|f| {
        std::ptr::fn_addr_eq(
            f,
            run as unsafe extern "C" fn(*mut c_void) -> RvReply,
        )
    }) {
        // SAFETY: completion transferred the sole wrapper ownership.
        let held = unsafe { Box::from_raw(work.data.cast::<Held>()) };
        *work = held.work;
    }
    reply
}
