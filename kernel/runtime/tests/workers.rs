//! Real blocked provider entries leave metadata and other slots runnable.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use reovim_host::provider;
use reovim_kernel_interface::execution::SharedBooted;
use reovim_kernel_interface::{
    Booted, Caller, Calls, Driver, DriverId, Error, Flags, Module, Op, Out, Rd,
    Reply, Rights,
};
use reovim_kernel_interface::{Kind, Token};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};

#[derive(Default)]
struct Gate {
    released: Mutex<bool>,
    wake: Condvar,
}

impl Gate {
    fn hold(&self) {
        let guard = self.released.lock().unwrap();
        drop(self.wake.wait_while(guard, |released| !*released).unwrap());
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.wake.notify_all();
    }
}

struct Shared {
    gate: Gate,
    entered: Sender<&'static str>,
    rd: AtomicU64,
    calls: AtomicUsize,
    hold_open: AtomicBool,
    watches: Mutex<Vec<bool>>,
    closed: Mutex<Vec<(u64, thread::ThreadId)>>,
    owner: Mutex<Option<thread::ThreadId>>,
    stopped: Mutex<Option<thread::ThreadId>>,
}

impl Module for Shared {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        *self.owner.lock().unwrap() = Some(thread::current().id());
        let rd = ctx.register(DriverId(0), home, Some("value"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.rd.store(rd.0, Ordering::Release);
        Ok(())
    }

    fn stop(&self) {
        *self.stopped.lock().unwrap() = Some(thread::current().id());
    }
}

impl Driver for Shared {
    fn open(&self, _: &dyn Calls, _: Rd, _: Rights) -> Reply<u64> {
        if self.hold_open.load(Ordering::Acquire) {
            self.entered.send("held-open").unwrap();
            self.gate.hold();
        }
        Reply::ok(41)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        _: usize,
    ) -> Reply<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::AcqRel);
        if at == 3 {
            let rd = Rd(self.rd.load(Ordering::Acquire));
            assert_eq!(ctx.unregister(rd), Err(Error::Busy));
            ctx.changed(rd, Kind::Modify).unwrap();
        }
        if at == 4 {
            ctx.reserve(Token(77)).unwrap();
            ctx.done(Token(77), Ok(Out::Bytes(b"early".to_vec()))).unwrap();
            return Reply::Pending(Token(77));
        }
        if at == 1 {
            self.entered.send("held").unwrap();
            self.gate.hold();
        }
        assert!(at != 2, "entered effect, outcome lost");
        Reply::ok(b"worker value".to_vec())
    }

    fn watch(&self, _: &dyn Calls, _: Rd, on: bool) -> Reply<()> {
        self.watches.lock().unwrap().push(on);
        Reply::Pending(Token(99))
    }

    fn close(&self, _: &dyn Calls, cookie: u64) -> Reply<()> {
        self.closed.lock().unwrap().push((cookie, thread::current().id()));
        Reply::ok(())
    }
}

fn progress(kernel: &Kernel, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !ready() {
        kernel.poll_workers(16);
        assert!(Instant::now() < until, "bounded progress deadline");
        thread::sleep(Duration::from_micros(100));
    }
}

fn entered_message(
    kernel: &Kernel,
    receiver: &Receiver<&'static str>,
) -> &'static str {
    let mut message = None;
    progress(kernel, || {
        message = receiver.try_recv().ok();
        message.is_some()
    });
    message.unwrap()
}

fn answer(
    kernel: &Kernel,
    caller: Caller,
    seq: &mut u64,
    op: Op,
) -> Result<Out, Error> {
    *seq += 1;
    let mut reply = kernel.submit(caller, *seq, op);
    progress(kernel, || {
        let Reply::Pending(token) = reply else { return true };
        *seq += 1;
        reply = kernel.submit(caller, *seq, Op::Ask { token });
        !matches!(reply, Reply::Pending(_))
    });
    let Reply::Ready(outcome) = reply else { unreachable!() };
    outcome
}

fn fixture() -> (Kernel, Arc<Shared>, Receiver<&'static str>) {
    let (entered, receiver) = channel();
    let shared = Arc::new(Shared {
        gate: Gate::default(),
        entered,
        rd: AtomicU64::new(0),
        calls: AtomicUsize::new(0),
        hold_open: AtomicBool::new(false),
        watches: Mutex::new(Vec::new()),
        closed: Mutex::new(Vec::new()),
        owner: Mutex::new(None),
        stopped: Mutex::new(None),
    });
    let booted = shared.clone();
    let endpoint = provider::parallel(move || SharedBooted {
        module: booted.clone(),
        drivers: vec![booted],
    })
    .unwrap();
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let module = kernel.load_provider("worker", 1, endpoint).unwrap();
    progress(&kernel, || kernel.provider_ready(module).unwrap());
    (kernel, shared, receiver)
}

#[test]
fn held_slot_replays_once_and_does_not_block_metadata_or_another_slot() {
    let (kernel, shared, entered) = fixture();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let (a, b) = (kernel.caller_new(), kernel.caller_new());
    let (mut sa, mut sb) = (0, 0);
    let Out::Handle(ha) =
        answer(&kernel, a, &mut sa, Op::Open { rd, rights: Rights::READ })
            .unwrap()
    else {
        panic!("open A")
    };
    let Out::Handle(hb) =
        answer(&kernel, b, &mut sb, Op::Open { rd, rights: Rights::READ })
            .unwrap()
    else {
        panic!("open B")
    };
    sa += 1;
    let request = Op::Read { h: ha, at: 1, len: 64 };
    let pending = kernel.submit(a, sa, request.clone());
    let Reply::Pending(token) = pending else { panic!("worker admission") };
    entered_message(&kernel, &entered);
    assert_eq!(kernel.submit(a, sa, request), pending);
    assert!(matches!(
        answer(&kernel, b, &mut sb, Op::Info { rd: ROOT }),
        Ok(Out::Info(_))
    ));
    assert_eq!(
        answer(&kernel, b, &mut sb, Op::Read { h: hb, at: 0, len: 64 }),
        Ok(Out::Bytes(b"worker value".to_vec()))
    );
    assert_eq!(shared.calls.load(Ordering::Acquire), 2);
    assert!(!*shared.gate.released.lock().unwrap());
    answer(&kernel, a, &mut sa, Op::Close { h: ha }).unwrap();
    assert_eq!(kernel.unload("worker"), Err(Error::Busy));
    assert!(shared.closed.lock().unwrap().is_empty(), "cookie remains leased");
    shared.gate.release();
    assert_eq!(
        answer(&kernel, a, &mut sa, Op::Ask { token }),
        Ok(Out::Bytes(b"worker value".to_vec()))
    );
    answer(&kernel, b, &mut sb, Op::Close { h: hb }).unwrap();
    progress(&kernel, || shared.closed.lock().unwrap().len() == 2);
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
    let owner = shared.owner.lock().unwrap().unwrap();
    assert_eq!(*shared.stopped.lock().unwrap(), Some(owner));
    assert!(
        shared
            .closed
            .lock()
            .unwrap()
            .iter()
            .all(|(cookie, thread)| *cookie == 41 && *thread == owner)
    );
}

struct Local {
    owner: thread::ThreadId,
    rd: Cell<Option<Rd>>,
    state: Rc<Cell<u64>>,
}

impl Module for Local {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        assert_eq!(thread::current().id(), self.owner);
        self.rd.set(Some(ctx.register(DriverId(0), home, Some("local"))?));
        ctx.report(self.rd.get().unwrap(), Flags::READ, &[])
    }
}

impl Driver for Local {
    fn open(&self, _: &dyn Calls, _: Rd, _: Rights) -> Reply<u64> {
        assert_eq!(thread::current().id(), self.owner);
        self.state.set(self.state.get() + 1);
        Reply::ok(self.state.get())
    }
}

#[test]
fn non_send_factory_result_is_constructed_and_served_on_its_owner() {
    let endpoint = provider::owner(|| {
        let local = Rc::new(Local {
            owner: thread::current().id(),
            rd: Cell::new(None),
            state: Rc::new(Cell::new(0)),
        });
        Booted { module: local.clone(), drivers: vec![local] }
    })
    .unwrap();
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let module = kernel.load_provider("local", 1, endpoint).unwrap();
    progress(&kernel, || kernel.provider_ready(module).unwrap());
    let caller = kernel.caller_new();
    let mut seq = 0;
    let Out::Rd(modules) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Lookup { rd: ROOT, name: "module".into() },
    )
    .unwrap() else {
        panic!("modules")
    };
    let Out::Rd(home) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Lookup { rd: modules, name: "local".into() },
    )
    .unwrap() else {
        panic!("home")
    };
    let Out::Rd(rd) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Lookup { rd: home, name: "local".into() },
    )
    .unwrap() else {
        panic!("local")
    };
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    answer(&kernel, caller, &mut seq, Op::Close { h }).unwrap();
    progress(&kernel, || kernel.unload("local") == Ok(()));
    kernel.poll_workers(16);
}

#[test]
fn ending_a_caller_during_open_closes_the_late_cookie_on_the_owner() {
    let (kernel, shared, entered) = fixture();
    shared.hold_open.store(true, Ordering::Release);
    let caller = kernel.caller_new();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let pending =
        kernel.submit(caller, 1, Op::Open { rd, rights: Rights::READ });
    assert!(matches!(pending, Reply::Pending(_)));
    assert_eq!(entered_message(&kernel, &entered), "held-open");
    kernel.caller_end(caller);
    assert_eq!(kernel.unload("worker"), Err(Error::Busy));
    assert!(shared.closed.lock().unwrap().is_empty());
    shared.gate.release();
    progress(&kernel, || !shared.closed.lock().unwrap().is_empty());
    let closed = shared.closed.lock().unwrap().clone();
    assert_eq!(closed, vec![(41, shared.owner.lock().unwrap().unwrap())]);
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
}

#[test]
fn full_root_credits_refuse_before_entry_but_control_and_metadata_progress() {
    let (kernel, shared, entered) = fixture();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let callers =
        [kernel.caller_new(), kernel.caller_new(), kernel.caller_new()];
    let mut seqs = [0, 0, 0];
    let mut handles = Vec::new();
    for i in 0..3 {
        let Out::Handle(h) = answer(
            &kernel,
            callers[i],
            &mut seqs[i],
            Op::Open { rd, rights: Rights::READ },
        )
        .unwrap() else {
            panic!("open")
        };
        handles.push(h);
    }
    for i in 0..2 {
        seqs[i] += 1;
        assert!(matches!(
            kernel.submit(
                callers[i],
                seqs[i],
                Op::Read { h: handles[i], at: 1, len: 64 }
            ),
            Reply::Pending(_)
        ));
        entered_message(&kernel, &entered);
    }
    assert_eq!(shared.calls.load(Ordering::Acquire), 2);
    assert_eq!(
        answer(
            &kernel,
            callers[2],
            &mut seqs[2],
            Op::Read { h: handles[2], at: 0, len: 64 }
        ),
        Err(Error::Busy)
    );
    let rejected_seq = seqs[2];
    assert_eq!(
        kernel.submit(
            callers[2],
            rejected_seq,
            Op::Read { h: handles[2], at: 0, len: 64 }
        ),
        Reply::err(Error::Busy)
    );
    assert!(matches!(
        answer(&kernel, callers[2], &mut seqs[2], Op::Info { rd }),
        Ok(Out::Info(_))
    ));
    for i in 0..3 {
        answer(&kernel, callers[i], &mut seqs[i], Op::Close { h: handles[i] })
            .unwrap();
    }
    assert_eq!(shared.calls.load(Ordering::Acquire), 2);
    shared.gate.release();
    progress(&kernel, || shared.closed.lock().unwrap().len() == 3);
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
}

#[test]
fn panic_after_entry_retains_an_execution_lost_receipt_without_reexecution() {
    use reovim_kernel_interface::execution::ServiceFault;
    let (kernel, shared, _) = fixture();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let caller = kernel.caller_new();
    let mut seq = 0;
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    seq += 1;
    let pending = kernel.submit(caller, seq, Op::Read { h, at: 2, len: 64 });
    assert!(matches!(pending, Reply::Pending(_)));
    progress(&kernel, || kernel.service_fault(caller).is_some());
    assert_eq!(kernel.service_fault(caller), Some(ServiceFault::ExecutionLost));
    assert_eq!(
        kernel.submit(caller, seq, Op::Read { h, at: 2, len: 64 }),
        pending
    );
    assert_eq!(shared.calls.load(Ordering::Acquire), 1);
    kernel.caller_end(caller);
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
}

#[test]
fn scoped_early_completion_and_watch_cleanup_keep_their_contracts() {
    let (kernel, shared, _) = fixture();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let caller = kernel.caller_new();
    let mut seq = 0;
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Read { h, at: 4, len: 64 }),
        Ok(Out::Bytes(b"early".to_vec()))
    );
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Read { h, at: 3, len: 64 }),
        Ok(Out::Bytes(b"worker value".to_vec()))
    );
    assert!(matches!(
        answer(&kernel, caller, &mut seq, Op::Info { rd }),
        Ok(Out::Info(_))
    ));
    answer(&kernel, caller, &mut seq, Op::Watch { h, on: true }).unwrap();
    answer(&kernel, caller, &mut seq, Op::Watch { h, on: false }).unwrap();
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Watch { h, on: true }),
        Err(Error::Busy)
    );
    answer(&kernel, caller, &mut seq, Op::Close { h }).unwrap();
    progress(&kernel, || !shared.closed.lock().unwrap().is_empty());
    assert_eq!(*shared.watches.lock().unwrap(), vec![true, false]);
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
}

#[test]
fn oversized_read_is_refused_before_a_slot_enters() {
    let (kernel, shared, _) = fixture();
    let caller = kernel.caller_new();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let mut seq = 0;
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Read { h, at: 0, len: u32::MAX }),
        Err(Error::NoSpace)
    );
    assert_eq!(shared.calls.load(Ordering::Acquire), 0);
    answer(&kernel, caller, &mut seq, Op::Close { h }).unwrap();
    progress(&kernel, || !shared.closed.lock().unwrap().is_empty());
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || shared.stopped.lock().unwrap().is_some());
}

struct Finalizer {
    shared: Arc<Shared>,
    dropping: Sender<thread::ThreadId>,
    release: Arc<Gate>,
}

impl Module for Finalizer {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        *self.shared.owner.lock().unwrap() = Some(thread::current().id());
        Ok(())
    }
    fn stop(&self) {
        self.shared.stop();
    }
}

impl Drop for Finalizer {
    fn drop(&mut self) {
        let _ = self.dropping.send(thread::current().id());
        self.release.hold();
    }
}

struct Empty;
impl Module for Empty {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}

#[test]
fn reload_waits_for_the_actual_owner_drop_acknowledgement() {
    let (kernel, shared, _) = fixture();
    progress(&kernel, || kernel.unload("worker") == Ok(()));
    progress(&kernel, || !kernel.workers_active());
    let (dropping, dropped) = channel();
    let release = Arc::new(Gate::default());
    let gate = release.clone();
    let state = shared.clone();
    let endpoint = provider::owner(move || Booted {
        module: Rc::new(Finalizer { shared: state, dropping, release: gate }),
        drivers: Vec::new(),
    })
    .unwrap();
    let module = kernel.load_provider("final", 0, endpoint).unwrap();
    progress(&kernel, || kernel.provider_ready(module).unwrap());
    let owner = shared.owner.lock().unwrap().unwrap();
    assert_eq!(kernel.unload("final"), Ok(()));
    let mut thread = None;
    progress(&kernel, || {
        thread = dropped.try_recv().ok();
        thread.is_some()
    });
    assert_eq!(thread, Some(owner));
    let made = Arc::new(AtomicUsize::new(0));
    let construction = made.clone();
    let next = provider::owner(move || {
        construction.fetch_add(1, Ordering::AcqRel);
        Booted { module: Rc::new(Empty), drivers: Vec::new() }
    })
    .unwrap();
    assert_eq!(
        kernel.load_provider("final", 0, next.clone()),
        Err(Error::Busy)
    );
    assert_eq!(made.load(Ordering::Acquire), 0);
    let caller = kernel.caller_new();
    assert!(matches!(
        kernel.submit(caller, 1, Op::Info { rd: ROOT }),
        Reply::Ready(Ok(Out::Info(_)))
    ));
    release.release();
    progress(&kernel, || !kernel.workers_active());
    let module = kernel.load_provider("final", 0, next).unwrap();
    progress(&kernel, || kernel.provider_ready(module).unwrap());
    assert_eq!(made.load(Ordering::Acquire), 1);
    assert_eq!(kernel.unload("final"), Ok(()));
    progress(&kernel, || !kernel.workers_active());
}

#[test]
fn cancellation_and_close_before_the_entry_permit_run_no_slot() {
    let (kernel, shared, entered) = fixture();
    let caller = kernel.caller_new();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let Reply::Pending(token) =
        kernel.submit(caller, 1, Op::Open { rd, rights: Rights::READ })
    else {
        panic!("admission")
    };
    assert_eq!(
        kernel.submit(caller, 2, Op::Cancel { token }),
        Reply::ok(Out::Unit)
    );
    progress(&kernel, || !kernel.workers_active());
    assert_eq!(
        kernel.submit(caller, 3, Op::Ask { token }),
        Reply::err(Error::Cancelled)
    );
    assert!(entered.try_recv().is_err());
    let mut seq = 3;
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    seq += 1;
    let Reply::Pending(token) =
        kernel.submit(caller, seq, Op::Read { h, at: 1, len: 64 })
    else {
        panic!("admission")
    };
    seq += 1;
    assert_eq!(
        kernel.submit(caller, seq, Op::Close { h }),
        Reply::ok(Out::Unit)
    );
    progress(&kernel, || !kernel.workers_active());
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Ask { token }),
        Err(Error::Cancelled)
    );
    assert!(entered.try_recv().is_err());
    assert_eq!(shared.calls.load(Ordering::Acquire), 0);
    assert_eq!(
        *shared.closed.lock().unwrap(),
        vec![(41, shared.owner.lock().unwrap().unwrap())]
    );
    assert_eq!(kernel.unload("worker"), Ok(()));
    progress(&kernel, || !kernel.workers_active());
}

#[test]
fn a_live_receipt_survives_its_callers_reply_window_traffic() {
    let (kernel, shared, entered) = fixture();
    let caller = kernel.caller_new();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let mut seq = 0;
    let Out::Handle(h) = answer(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    )
    .unwrap() else {
        panic!("open")
    };
    seq += 1;
    let first = seq;
    let op = Op::Read { h, at: 1, len: 64 };
    let pending = kernel.submit(caller, seq, op.clone());
    let Reply::Pending(token) = pending else { panic!("admission") };
    entered_message(&kernel, &entered);
    for _ in 0..Limits::default().reply_window * 2 {
        seq += 1;
        assert!(matches!(
            kernel.submit(caller, seq, Op::Info { rd: ROOT }),
            Reply::Ready(Ok(Out::Info(_)))
        ));
    }
    assert_eq!(kernel.submit(caller, first, op.clone()), pending);
    assert_eq!(shared.calls.load(Ordering::Acquire), 1);
    shared.gate.release();
    assert_eq!(
        answer(&kernel, caller, &mut seq, Op::Ask { token }),
        Ok(Out::Bytes(b"worker value".to_vec()))
    );
    assert_eq!(kernel.submit(caller, first, op), Reply::err(Error::Stale));
    assert_eq!(shared.calls.load(Ordering::Acquire), 1);
    answer(&kernel, caller, &mut seq, Op::Close { h }).unwrap();
    progress(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("worker"), Ok(()));
    progress(&kernel, || !kernel.workers_active());
}

#[test]
fn wire_service_loss_closes_the_link_without_a_retryable_reply() {
    use reovim_kernel_interface::execution::ServiceFault;
    use reovim_kernel_interface::wire::{self, Message};
    use reovim_kernel_runtime::{Connection, NoLoader};
    let (kernel, shared, _) = fixture();
    let rd = Rd(shared.rd.load(Ordering::Acquire));
    let mut connection = Connection::new();
    let connect = Message::Connect { credential: Vec::new(), session: None };
    assert!(
        connection
            .handle(&kernel, &wire::encode(1, &connect), &mut NoLoader)
            .is_some()
    );
    let open = Message::Request(Op::Open { rd, rights: Rights::READ });
    let mut reply = connection
        .handle(&kernel, &wire::encode(2, &open), &mut NoLoader)
        .unwrap();
    let mut seq = 2;
    progress(&kernel, || {
        let (_, Message::Reply(Reply::Pending(token))) =
            wire::decode(&reply).unwrap()
        else {
            return true;
        };
        seq += 1;
        let ask = Message::Request(Op::Ask { token });
        reply = connection
            .handle(&kernel, &wire::encode(seq, &ask), &mut NoLoader)
            .unwrap();
        !matches!(
            wire::decode(&reply).unwrap().1,
            Message::Reply(Reply::Pending(_))
        )
    });
    let (_, Message::Reply(Reply::Ready(Ok(Out::Handle(h))))) =
        wire::decode(&reply).unwrap()
    else {
        panic!("open")
    };
    seq += 1;
    let read = Message::Request(Op::Read { h, at: 2, len: 64 });
    let bytes = wire::encode(seq, &read);
    let reply = connection.handle(&kernel, &bytes, &mut NoLoader).unwrap();
    let (_, Message::Reply(Reply::Pending(token))) =
        wire::decode(&reply).unwrap()
    else {
        panic!("admission")
    };
    progress(&kernel, || {
        seq += 1;
        let ask = wire::encode(seq, &Message::Request(Op::Ask { token }));
        connection.handle(&kernel, &ask, &mut NoLoader).is_none()
    });
    assert_eq!(connection.service_fault(), Some(ServiceFault::ExecutionLost));
    assert!(connection.handle(&kernel, &bytes, &mut NoLoader).is_none());
    assert_eq!(shared.calls.load(Ordering::Acquire), 1);
    progress(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("worker"), Ok(()));
    progress(&kernel, || !kernel.workers_active());
}
