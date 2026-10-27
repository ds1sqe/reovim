use super::*;
use alloc::boxed::Box;
use core::sync::atomic::AtomicUsize;
use std::sync::mpsc;
use std::time::{Duration, Instant};

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Default)]
struct Counts {
    ran: AtomicUsize,
    cancelled: AtomicUsize,
    dropped: AtomicUsize,
    stopped: AtomicUsize,
}

struct Data {
    started: mpsc::Sender<()>,
    held: mpsc::Receiver<()>,
    counts: Arc<Counts>,
    reply: RvReply,
}

unsafe extern "C" fn run(data: *mut c_void) -> RvReply {
    // SAFETY: the test capsule is owned by this execution until transfer.
    let data = unsafe { &*data.cast::<Data>() };
    data.counts.ran.fetch_add(1, Ordering::SeqCst);
    data.started.send(()).unwrap();
    data.held.recv().unwrap();
    data.reply
}

unsafe extern "C" fn cancel(data: *mut c_void) {
    // SAFETY: cancellation touches only the independent atomic counter.
    let data = unsafe { &*data.cast::<Data>() };
    data.counts.cancelled.fetch_add(1, Ordering::SeqCst);
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    // SAFETY: destruction has the sole lease after execution has ended.
    let data = unsafe { Box::from_raw(data.cast::<Data>()) };
    data.counts.dropped.fetch_add(1, Ordering::SeqCst);
}

unsafe extern "C" fn stop(data: *mut c_void) {
    // SAFETY: Scope's keep pins the counter through its finalizer.
    let counts = unsafe { &*data.cast::<Counts>() };
    counts.stopped.fetch_add(1, Ordering::SeqCst);
}

fn scope(counts: Arc<Counts>) -> Arc<Scope> {
    let module = RvModule {
        magic: crate::MAGIC,
        abi: crate::ABI,
        name: c"work".as_ptr(),
        ctx: Arc::as_ptr(&counts).cast_mut().cast(),
        start: None,
        stop: Some(stop),
        drivers: core::ptr::null(),
        driver_count: 0,
    };
    let scope = Scope::new(&module, counts, None);
    scope.bound();
    scope
}

fn capsule(
    counts: Arc<Counts>,
) -> (RvOwnedWork, mpsc::Sender<()>, mpsc::Receiver<()>) {
    let (release, held) = mpsc::channel();
    let (started, running) = mpsc::channel();
    let data = Box::new(Data { started, held, counts, reply: RvReply::ok(7) });
    let work = RvOwnedWork {
        data: Box::into_raw(data).cast(),
        bytes: 3,
        run: Some(run),
        cancel: Some(cancel),
        drop: Some(destroy),
    };
    (work, release, running)
}

fn completion(scope: &Scope, id: u64) -> (RvReply, RvOwnedWork) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let (reply, work) = scope.poll(id).unwrap();
        if reply.status != crate::PENDING {
            return (reply, work);
        }
        assert!(Instant::now() < end, "owned native work did not complete");
        std::thread::yield_now();
    }
}

fn dropped(counts: &Counts) {
    let end = Instant::now() + Duration::from_secs(5);
    while counts.dropped.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < end, "released capsule was not destroyed");
        std::thread::yield_now();
    }
}

#[test]
fn refusal_keeps_ownership_and_never_executes_or_cancels() {
    let _serial = SERIAL.lock().unwrap();
    let counts = Arc::new(Counts::default());
    let scope = scope(counts.clone());
    let (mut work, _release, _started) = capsule(counts.clone());
    work.bytes = BYTES + 1;
    assert_eq!(scope.start(work), Err(Error::NoSpace));
    assert_eq!(counts.ran.load(Ordering::SeqCst), 0);
    assert_eq!(counts.cancelled.load(Ordering::SeqCst), 0);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    // SAFETY: refused admission left this descriptor owned by the caller.
    unsafe { destroy(work.data) };
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn completion_transfers_data_once_after_the_real_worker_returns() {
    let _serial = SERIAL.lock().unwrap();
    let counts = Arc::new(Counts::default());
    let scope = scope(counts.clone());
    let (work, release, started) = capsule(counts.clone());
    let id = scope.start(work).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let (pending, empty) = scope.poll(id).unwrap();
    assert_eq!(pending, RvReply::pending(id));
    assert!(empty.run.is_none());
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    let (reply, taken) = completion(&scope, id);
    assert_eq!(reply, RvReply::ok(7));
    assert_eq!(taken.data, work.data);
    assert_eq!(counts.ran.load(Ordering::SeqCst), 1);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    assert!(matches!(scope.poll(id), Err(Error::Invalid)));
    // SAFETY: the completed poll transferred ownership back to this caller.
    unsafe { destroy(taken.data) };
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn close_returns_while_work_is_held_and_pins_finalization() {
    let _serial = SERIAL.lock().unwrap();
    let counts = Arc::new(Counts::default());
    let scope = scope(counts.clone());
    let weak = Arc::downgrade(&scope);
    let owner = Owner(scope.clone());
    let (work, release, started) = capsule(counts.clone());
    let id = scope.start(work).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(owner);
    assert!(matches!(scope.poll(id), Err(Error::Invalid)));
    assert!(counts.cancelled.load(Ordering::SeqCst) > 0);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    assert_eq!(counts.stopped.load(Ordering::SeqCst), 0);
    drop(scope);
    assert!(weak.upgrade().is_some());
    release.send(()).unwrap();
    dropped(&counts);
    let end = Instant::now() + Duration::from_secs(5);
    while counts.stopped.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < end, "native binding was not finalized");
        std::thread::yield_now();
    }
    assert!(weak.upgrade().is_none());
    assert_eq!(counts.stopped.load(Ordering::SeqCst), 1);
}

#[test]
fn bindings_share_the_host_input_admission_bound() {
    let _serial = SERIAL.lock().unwrap();
    let counts = Arc::new(Counts::default());
    let first = scope(counts.clone());
    let second = scope(counts.clone());
    let (mut work, release, started) = capsule(counts.clone());
    work.bytes = BYTES;
    let id = first.start(work).unwrap();
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let (refused, _release, _started) = capsule(counts.clone());
    assert_eq!(second.start(refused), Err(Error::NoSpace));
    assert_eq!(counts.ran.load(Ordering::SeqCst), 1);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    // SAFETY: shared admission refusal left ownership with this caller.
    unsafe { destroy(refused.data) };
    release.send(()).unwrap();
    let (_, taken) = completion(&first, id);
    // SAFETY: completed poll transferred the admitted descriptor back.
    unsafe { destroy(taken.data) };
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 2);
}

#[test]
fn completed_pending_and_failure_transfer_the_descriptor() {
    let _serial = SERIAL.lock().unwrap();
    for reply in [RvReply::pending(0), RvReply::err(Error::Unsupported)] {
        returned(reply);
    }
}

fn returned(reply: RvReply) {
    let counts = Arc::new(Counts::default());
    let scope = scope(counts.clone());
    let (work, release, _started) = capsule(counts.clone());
    // SAFETY: the caller still owns its unpublished test capsule.
    unsafe { (*work.data.cast::<Data>()).reply = reply };
    let id = scope.start(work).unwrap();
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (got, taken) = scope.poll(id).unwrap();
        if taken.run.is_some() {
            assert_eq!(got, reply);
            // SAFETY: completed poll transfers sole ownership even on error.
            unsafe { destroy(taken.data) };
            break;
        }
        assert!(Instant::now() < deadline, "descriptor was not transferred");
        std::thread::yield_now();
    }
    assert!(matches!(scope.poll(id), Err(Error::Invalid)));
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 1);
}
