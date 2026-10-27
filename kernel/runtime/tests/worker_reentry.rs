//! Owner callbacks borrow their chain's execution credit, not another root.

use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use reovim_host::provider;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Module, Op, Out, Rd, Reply,
    Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits};

struct Node {
    name: &'static str,
    barrier: Option<Arc<Barrier>>,
    own: Arc<AtomicU64>,
    other: Arc<AtomicU64>,
    trace: Arc<Mutex<Vec<(&'static str, thread::ThreadId)>>>,
}

impl Module for Node {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("value"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.own.store(rd.0, Ordering::Release);
        Ok(())
    }
}

impl Driver for Node {
    fn open(&self, _: &dyn Calls, _: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(17)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        at: u64,
        _: usize,
    ) -> Reply<Vec<u8>> {
        self.trace.lock().unwrap().push((self.name, thread::current().id()));
        let at =
            self.barrier.as_ref().filter(|_| at == 99).map_or(at, |barrier| {
                barrier.wait();
                1
            });
        if at == 0 {
            return Reply::ok(b"terminal".to_vec());
        }
        let rd = Rd(self.other.load(Ordering::Acquire));
        let open = await_slot(ctx, Op::Open { rd, rights: Rights::READ });
        let Reply::Ready(Ok(Out::Handle(h))) = open else {
            return refusal(&open);
        };
        let answer = await_slot(ctx, Op::Read { h, at: at - 1, len: 64 });
        ctx.submit(Op::Close { h });
        match answer {
            Reply::Ready(Ok(Out::Bytes(bytes))) => Reply::ok(bytes),
            other => refusal(&other),
        }
    }

    fn close(&self, _: &dyn Calls, _: u64) -> Reply<()> {
        Reply::ok(())
    }
}

const fn refusal(reply: &Reply<Out>) -> Reply<Vec<u8>> {
    match reply {
        Reply::Ready(Err(error)) => Reply::err(*error),
        _ => Reply::err(Error::Invalid),
    }
}

fn await_slot(ctx: &dyn Calls, op: Op) -> Reply<Out> {
    let mut reply = ctx.submit(op);
    while let Reply::Pending(token) = reply {
        reply = ctx.submit(Op::Ask { token });
        thread::yield_now();
    }
    reply
}

fn pump(kernel: &Kernel, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        kernel.poll_workers(16);
        assert!(Instant::now() < until, "no chain progress");
        thread::sleep(Duration::from_micros(100));
    }
}

fn request(
    kernel: &Kernel,
    caller: reovim_kernel_interface::Caller,
    seq: &mut u64,
    op: Op,
) -> Reply<Out> {
    *seq += 1;
    let mut reply = kernel.submit(caller, *seq, op);
    pump(kernel, || {
        let Reply::Pending(token) = reply else { return true };
        *seq += 1;
        reply = kernel.submit(caller, *seq, Op::Ask { token });
        !matches!(reply, Reply::Pending(_))
    });
    reply
}

#[test]
fn a_b_a_uses_the_original_owner_and_keeps_depth_across_workers() {
    let a = Arc::new(AtomicU64::new(0));
    let b = Arc::new(AtomicU64::new(0));
    let trace = Arc::new(Mutex::new(Vec::new()));
    let limit = 6;
    let kernel = Kernel::new(
        || 1,
        Heap::default,
        Limits { reentry: limit, ..Limits::default() },
    );
    for (name, own, other) in [("a", a.clone(), b.clone()), ("b", b, a.clone())]
    {
        let trace = trace.clone();
        let endpoint = provider::owner(move || {
            let node = Rc::new(Node { name, own, other, trace, barrier: None });
            Booted { module: node.clone(), drivers: vec![node] }
        })
        .unwrap();
        let module = kernel.load_provider(name, 1, endpoint).unwrap();
        pump(&kernel, || kernel.provider_ready(module).unwrap());
    }
    let caller = kernel.caller_new();
    let mut seq = 0;
    let rd = Rd(a.load(Ordering::Acquire));
    let Reply::Ready(Ok(Out::Handle(h))) = request(
        &kernel,
        caller,
        &mut seq,
        Op::Open { rd, rights: Rights::READ },
    ) else {
        panic!("open A")
    };
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Read { h, at: 2, len: 64 }),
        Reply::ok(Out::Bytes(b"terminal".to_vec()))
    );
    let visited = trace.lock().unwrap().clone();
    assert_eq!(
        visited.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        vec!["a", "b", "a"]
    );
    assert_eq!(visited[0].1, visited[2].1);
    assert_ne!(visited[0].1, visited[1].1);
    trace.lock().unwrap().clear();
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Read { h, at: 100, len: 64 }),
        Reply::err(Error::Busy)
    );
    let visited = trace.lock().unwrap().clone();
    assert_eq!(visited.len(), usize::from(limit));
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Close { h }),
        Reply::ok(Out::Unit)
    );
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("a"), Ok(()));
    assert_eq!(kernel.unload("b"), Ok(()));
    pump(&kernel, || !kernel.workers_active());
}

#[test]
fn two_roots_requesting_each_others_owner_refuse_the_cycle() {
    let a = Arc::new(AtomicU64::new(0));
    let b = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(Barrier::new(2));
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    for (name, own, other) in
        [("a", a.clone(), b.clone()), ("b", b.clone(), a.clone())]
    {
        let barrier = barrier.clone();
        let endpoint = provider::owner(move || {
            let node = Rc::new(Node {
                name,
                own,
                other,
                barrier: Some(barrier),
                trace: Arc::new(Mutex::new(Vec::new())),
            });
            Booted { module: node.clone(), drivers: vec![node] }
        })
        .unwrap();
        let module = kernel.load_provider(name, 1, endpoint).unwrap();
        pump(&kernel, || kernel.provider_ready(module).unwrap());
    }
    let callers = [kernel.caller_new(), kernel.caller_new()];
    let mut seqs = [0, 0];
    let mut handles = Vec::new();
    for (i, rd) in [a.load(Ordering::Acquire), b.load(Ordering::Acquire)]
        .into_iter()
        .enumerate()
    {
        let Reply::Ready(Ok(Out::Handle(h))) = request(
            &kernel,
            callers[i],
            &mut seqs[i],
            Op::Open { rd: Rd(rd), rights: Rights::READ },
        ) else {
            panic!("open")
        };
        handles.push(h);
    }
    let mut replies: Vec<_> = (0..2)
        .map(|i| {
            seqs[i] += 1;
            kernel.submit(
                callers[i],
                seqs[i],
                Op::Read { h: handles[i], at: 99, len: 64 },
            )
        })
        .collect();
    pump(&kernel, || {
        for i in 0..2 {
            poll_reply(&kernel, callers[i], &mut seqs[i], &mut replies[i]);
        }
        replies.iter().all(|r| matches!(r, Reply::Ready(_)))
    });
    assert!(replies.contains(&Reply::err(Error::Busy)));
    assert!(replies.contains(&Reply::ok(Out::Bytes(b"terminal".to_vec()))));
    for i in 0..2 {
        assert_eq!(
            request(
                &kernel,
                callers[i],
                &mut seqs[i],
                Op::Close { h: handles[i] }
            ),
            Reply::ok(Out::Unit)
        );
    }
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(kernel.unload("a"), Ok(()));
    assert_eq!(kernel.unload("b"), Ok(()));
    pump(&kernel, || !kernel.workers_active());
}

fn poll_reply(
    kernel: &Kernel,
    caller: reovim_kernel_interface::Caller,
    seq: &mut u64,
    reply: &mut Reply<Out>,
) {
    if let Reply::Pending(token) = reply {
        *seq += 1;
        *reply = kernel.submit(caller, *seq, Op::Ask { token: *token });
    }
}
