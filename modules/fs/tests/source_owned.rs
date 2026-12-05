//! Source/2 lease lifetime through the real owned Fs provider.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use reovim_host::{clock, provider};
use reovim_kernel_interface::{
    Booted, Caller, Calls, Driver, Error, Handle, Hash, Module, Op, Out, Rd,
    Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use reovim_sdk::{decode, source2};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("reovim-fs-owned-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("word"), b"receive").unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("failed owned Fs fixture: {}", self.0.display());
            return;
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pump(kernel: &Kernel, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        kernel.poll_workers(16);
        assert!(Instant::now() < deadline, "owned Fs did not settle");
        std::thread::yield_now();
    }
}

fn request(
    kernel: &Kernel,
    caller: Caller,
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

fn ready(kernel: &Kernel, caller: Caller, seq: &mut u64, op: Op) -> Out {
    match request(kernel, caller, seq, op) {
        Reply::Ready(Ok(out)) => out,
        other => panic!("expected Ready(Ok), got {other:?}"),
    }
}

fn lookup(
    kernel: &Kernel,
    caller: Caller,
    seq: &mut u64,
    rd: Rd,
    name: &str,
) -> Rd {
    let op = Op::Lookup { rd, name: name.into() };
    let Out::Rd(rd) = ready(kernel, caller, seq, op) else {
        panic!("lookup result")
    };
    rd
}

fn open(kernel: &Kernel, caller: Caller, seq: &mut u64, rd: Rd) -> Handle {
    let op = Op::Open { rd, rights: Rights::READ };
    let Out::Handle(h) = ready(kernel, caller, seq, op) else {
        panic!("open result")
    };
    h
}

fn lease(
    kernel: &Kernel,
    caller: Caller,
    seq: &mut u64,
    issuer: Handle,
) -> source2::Lease {
    let op =
        Op::Call { h: issuer, api: source2::hash(), method: 0, input: vec![] };
    let Out::Bytes(wire) = ready(kernel, caller, seq, op) else {
        panic!("lease result")
    };
    decode(&wire).unwrap()
}

fn file(kernel: &Kernel, caller: Caller, seq: &mut u64) -> Rd {
    let home = lookup(kernel, caller, seq, ROOT, "module");
    let home = lookup(kernel, caller, seq, home, "fs");
    let home = lookup(kernel, caller, seq, home, "root");
    lookup(kernel, caller, seq, home, "word")
}

fn gone(kernel: &Kernel, caller: Caller, seq: &mut u64, over: Rd) {
    assert_eq!(
        request(kernel, caller, seq, Op::Info { rd: over }),
        Reply::err(Error::Invalid)
    );
    let op = Op::Open { rd: over, rights: Rights::READ };
    assert_eq!(request(kernel, caller, seq, op), Reply::err(Error::Invalid));
}

fn finish(kernel: &Kernel, caller: Caller) {
    kernel.caller_end(caller);
    assert_eq!(kernel.unload("fs"), Ok(()));
    pump(kernel, || !kernel.workers_active());
}

#[derive(Default)]
struct Claim {
    target: Option<Rd>,
    cookie: Option<u64>,
    released: bool,
    closes: usize,
}

#[derive(Default)]
struct Gate {
    state: Mutex<Claim>,
    wake: Condvar,
}

impl Gate {
    fn arm(&self, over: Rd) {
        self.state.lock().unwrap().target = Some(over);
    }

    fn cookie(&self) -> Option<u64> {
        self.state.lock().unwrap().cookie
    }

    fn release(&self) {
        self.state.lock().unwrap().released = true;
        self.wake.notify_all();
    }

    fn closes(&self) -> usize {
        self.state.lock().unwrap().closes
    }
}

struct HeldFs {
    module: Rc<dyn Module>,
    driver: Rc<dyn Driver>,
    gate: Arc<Gate>,
}

impl Module for HeldFs {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.module.start(ctx, home)
    }

    fn stop(&self) {
        self.module.stop();
    }
}

impl Driver for HeldFs {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.driver.lookup(ctx, rd, name)
    }

    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let selected = self.gate.state.lock().unwrap().target == Some(rd);
        let reply = self.driver.open(ctx, rd, rights);
        if !selected {
            return reply;
        }
        let Reply::Ready(Ok(cookie)) = reply else {
            panic!("selected real Fs open did not claim a cookie")
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut claim = self.gate.state.lock().unwrap();
        claim.cookie = Some(cookie);
        self.gate.wake.notify_all();
        while !claim.released {
            let (next, _) = self
                .gate
                .wake
                .wait_timeout(claim, Duration::from_millis(10))
                .unwrap();
            claim = next;
            assert!(Instant::now() < deadline, "held Fs open was not released");
        }
        drop(claim);
        Reply::ok(cookie)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.driver.read(ctx, cookie, at, len)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.driver.call(ctx, cookie, api, method, input)
    }

    fn close(&self, ctx: &dyn Calls, cookie: u64) -> Reply<()> {
        let mut claim = self.gate.state.lock().unwrap();
        if claim.cookie == Some(cookie) {
            claim.closes += 1;
        }
        drop(claim);
        self.driver.close(ctx, cookie)
    }
}

#[test]
fn owned_source2_issuer_and_last_reader_retire_their_exact_overs() {
    let dir = Dir::new("normal");
    let root = dir.0.to_str().unwrap().to_string();
    let endpoint =
        provider::owner(move || reovim_module_fs::boot(&root)).unwrap();
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let module = kernel.load_provider("fs", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).unwrap());

    let caller = kernel.caller_new();
    let mut seq = 0;
    let file = file(&kernel, caller, &mut seq);

    let issuer = open(&kernel, caller, &mut seq, file);
    let unused = lease(&kernel, caller, &mut seq, issuer);
    assert_eq!(unused.length, 7);
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Info { rd: unused.over }),
        Reply::err(Error::Invalid)
    );

    let issuer = open(&kernel, caller, &mut seq, file);
    let claimed = lease(&kernel, caller, &mut seq, issuer);
    let reader = open(&kernel, caller, &mut seq, claimed.over);
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    pump(&kernel, || !kernel.workers_active());
    let Out::Bytes(bytes) =
        ready(&kernel, caller, &mut seq, Op::Read { h: reader, at: 0, len: 7 })
    else {
        panic!("leased bytes")
    };
    assert_eq!(bytes, b"receive");
    ready(&kernel, caller, &mut seq, Op::Close { h: reader });
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Info { rd: claimed.over }),
        Reply::err(Error::Invalid)
    );

    finish(&kernel, caller);
}

#[test]
fn queued_source2_open_cancel_keeps_issuer_cleanup_authoritative() {
    let dir = Dir::new("queued");
    let root = dir.0.to_str().unwrap().to_string();
    let endpoint =
        provider::owner(move || reovim_module_fs::boot(&root)).unwrap();
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let module = kernel.load_provider("fs", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).unwrap());
    let caller = kernel.caller_new();
    let mut seq = 0;
    let file = file(&kernel, caller, &mut seq);
    let issuer = open(&kernel, caller, &mut seq, file);
    let unused = lease(&kernel, caller, &mut seq, issuer);

    seq += 1;
    let op = Op::Open { rd: unused.over, rights: Rights::READ };
    let Reply::Pending(token) = kernel.submit(caller, seq, op) else {
        panic!("owned over open must defer")
    };
    seq += 1;
    assert_eq!(
        kernel.submit(caller, seq, Op::Cancel { token }),
        Reply::ok(Out::Unit)
    );
    seq += 1;
    assert_eq!(
        kernel.submit(caller, seq, Op::Ask { token }),
        Reply::err(Error::Cancelled)
    );
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    pump(&kernel, || !kernel.workers_active());
    gone(&kernel, caller, &mut seq, unused.over);
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Ask { token }),
        Reply::err(Error::Invalid)
    );

    let issuer = open(&kernel, caller, &mut seq, file);
    let fresh = lease(&kernel, caller, &mut seq, issuer);
    let reader = open(&kernel, caller, &mut seq, fresh.over);
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    let Out::Bytes(bytes) =
        ready(&kernel, caller, &mut seq, Op::Read { h: reader, at: 0, len: 7 })
    else {
        panic!("fresh leased bytes")
    };
    assert_eq!(bytes, b"receive");
    ready(&kernel, caller, &mut seq, Op::Close { h: reader });
    pump(&kernel, || !kernel.workers_active());
    gone(&kernel, caller, &mut seq, fresh.over);
    finish(&kernel, caller);
}

#[test]
fn entered_source2_open_cancel_closes_the_claimed_cookie_once() {
    let dir = Dir::new("entered");
    let root = dir.0.to_str().unwrap().to_string();
    let gate = Arc::new(Gate::default());
    let worker_gate = gate.clone();
    let endpoint = provider::owner(move || {
        let boot = reovim_module_fs::boot(&root);
        let wrapped = Rc::new(HeldFs {
            module: boot.module,
            driver: boot.drivers.into_iter().next().unwrap(),
            gate: worker_gate,
        });
        Booted { module: wrapped.clone(), drivers: vec![wrapped] }
    })
    .unwrap();
    let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
    let module = kernel.load_provider("fs", 1, endpoint).unwrap();
    pump(&kernel, || kernel.provider_ready(module).unwrap());
    let caller = kernel.caller_new();
    let mut seq = 0;
    let file = file(&kernel, caller, &mut seq);
    let issuer = open(&kernel, caller, &mut seq, file);
    let claimed = lease(&kernel, caller, &mut seq, issuer);
    gate.arm(claimed.over);

    seq += 1;
    let op = Op::Open { rd: claimed.over, rights: Rights::READ };
    let Reply::Pending(token) = kernel.submit(caller, seq, op) else {
        panic!("selected owned over open must defer")
    };
    pump(&kernel, || gate.cookie().is_some());
    seq += 1;
    assert_eq!(
        kernel.submit(caller, seq, Op::Cancel { token }),
        Reply::ok(Out::Unit)
    );
    seq += 1;
    assert_eq!(
        kernel.submit(caller, seq, Op::Ask { token }),
        Reply::err(Error::Cancelled)
    );
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    gate.release();
    pump(&kernel, || !kernel.workers_active());
    assert_eq!(gate.closes(), 1, "real Fs cookie closed once");
    gone(&kernel, caller, &mut seq, claimed.over);
    assert_eq!(
        request(&kernel, caller, &mut seq, Op::Ask { token }),
        Reply::err(Error::Invalid)
    );

    let issuer = open(&kernel, caller, &mut seq, file);
    let fresh = lease(&kernel, caller, &mut seq, issuer);
    let reader = open(&kernel, caller, &mut seq, fresh.over);
    ready(&kernel, caller, &mut seq, Op::Close { h: issuer });
    let Out::Bytes(bytes) =
        ready(&kernel, caller, &mut seq, Op::Read { h: reader, at: 0, len: 7 })
    else {
        panic!("fresh leased bytes")
    };
    assert_eq!(bytes, b"receive");
    ready(&kernel, caller, &mut seq, Op::Close { h: reader });
    pump(&kernel, || !kernel.workers_active());
    gone(&kernel, caller, &mut seq, fresh.over);
    finish(&kernel, caller);
}
