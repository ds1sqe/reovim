//! Retirement is an invocation effect; it never revokes the active slot.
mod worker_schedules;
use reovim_kernel_interface::execution::ServiceFault;
use reovim_kernel_interface::{Calls, Driver, Event, Kind, Module};
use std::cell::Cell;
use std::rc::Rc;
use worker_schedules::*;

fn events(
    kernel: &Kernel,
    observer: &mut Client,
    cursor: u64,
) -> (Vec<Event>, u64) {
    let Reply::Ready(Ok(Out::Events { events, cursor, .. })) =
        observer.submit(kernel, Op::Since { cursor })
    else {
        panic!("events")
    };
    (events, cursor)
}

fn watching(
    kernel: &Kernel,
    worker: &Executor,
    rd: Rd,
) -> (Client, Handle, u64) {
    let mut observer = Client::new(kernel);
    let h = observer.open(kernel, worker, rd, 22);
    let subject = h;
    observer.submit(kernel, Op::Watch { h, on: true });
    kernel.poll_workers(16);
    let watch = worker.next();
    worker.permit(kernel, watch.id);
    worker.finish(kernel, watch.id, Reply::ok(Out::Unit));
    let Reply::Ready(Ok(Out::Rd(parent))) =
        observer.submit(kernel, Op::Parent { rd })
    else {
        panic!("parent")
    };
    let Reply::Ready(Ok(Out::Handle(h))) =
        observer.submit(kernel, Op::Open { rd: parent, rights: Rights::READ })
    else {
        panic!("home")
    };
    observer.submit(kernel, Op::Watch { h, on: true });
    let (_, cursor) = events(kernel, &mut observer, 0);
    (observer, subject, cursor)
}

fn retired(events: &[Event], rd: Rd) {
    let gone: Vec<_> =
        events.iter().filter(|e| e.rd == rd && e.kind == Kind::Gone).collect();
    let deleted: Vec<_> = events
        .iter()
        .filter(|e| e.child == Some(rd) && e.kind == Kind::Delete)
        .collect();
    assert_eq!(gone.len(), 1, "one Gone per retirement");
    assert_eq!(deleted.len(), 1, "one Delete per retirement");
    assert!(gone[0].seq < deleted[0].seq);
}

#[test]
fn served_retirement_waits_for_return_and_precedes_reply_and_watch_observation()
{
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Owner);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (mut observer, held, cursor) = watching(&kernel, &p, rd);
    let (token, read) = client.read(&kernel, &p, h);
    p.permit(&kernel, read.id);
    assert_eq!(
        *p.call(&kernel, read.id, CallsRequest::Unregister(rd)).lock().unwrap(),
        Some(Reply::err(Error::Busy))
    );
    assert_eq!(
        *p.call(&kernel, read.id, CallsRequest::Retire(Rd(0))).lock().unwrap(),
        Some(Reply::err(Error::Denied))
    );
    for _ in 0..2 {
        assert_eq!(
            *p.call(&kernel, read.id, CallsRequest::Retire(rd)).lock().unwrap(),
            Some(Reply::ok(Out::Unit))
        );
    }
    assert!(matches!(
        observer.submit(&kernel, Op::Info { rd }),
        Reply::Ready(Ok(Out::Info(_)))
    ));
    assert_eq!(events(&kernel, &mut observer, cursor).0, vec![]);
    p.finish(&kernel, read.id, Reply::ok(Out::Bytes(b"last".to_vec())));
    assert_eq!(
        observer.submit(&kernel, Op::Read { h: held, at: 0, len: 64 }),
        Reply::err(Error::Gone)
    );
    let (seen, after) = events(&kernel, &mut observer, cursor);
    retired(&seen, rd);
    assert_eq!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::ok(Out::Bytes(b"last".to_vec()))
    );
    p.finish(&kernel, read.id, Reply::ok(Out::Bytes(b"duplicate".to_vec())));
    assert_eq!(events(&kernel, &mut observer, after).0, vec![]);
}

#[test]
fn retirement_precedes_pending_binding_and_is_not_repeated_by_done() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (mut observer, held, cursor) = watching(&kernel, &p, rd);
    let (token, read) = client.read(&kernel, &p, h);
    p.permit(&kernel, read.id);
    assert_eq!(
        *p.call(&kernel, read.id, CallsRequest::Retire(rd)).lock().unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    p.finish(&kernel, read.id, Reply::Pending(Token(77)));
    assert_eq!(
        observer.submit(&kernel, Op::Read { h: held, at: 0, len: 64 }),
        Reply::err(Error::Gone)
    );
    let (seen, after) = events(&kernel, &mut observer, cursor);
    retired(&seen, rd);
    assert_eq!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::Pending(token)
    );
    client.submit(&kernel, Op::Close { h });
    kernel.poll_workers(16);
    let close = p.next();
    p.permit(&kernel, close.id);
    assert_eq!(
        *p.call(
            &kernel,
            close.id,
            CallsRequest::Done(Token(77), Err(Error::Gone))
        )
        .lock()
        .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
    assert_eq!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::err(Error::Gone)
    );
    assert_eq!(events(&kernel, &mut observer, after).0, vec![]);
}

#[test]
fn recorded_retirement_applies_once_when_execution_is_lost() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (mut observer, held, cursor) = watching(&kernel, &p, rd);
    let (_, read) = client.read(&kernel, &p, h);
    p.permit(&kernel, read.id);
    p.call(&kernel, read.id, CallsRequest::Retire(rd));
    p.event(
        &kernel,
        ExecutionEvent::Finished {
            invocation: read.id,
            queued_at: 0,
            result: Err(ServiceFault::ExecutionLost),
        },
    );
    assert_eq!(
        kernel.service_fault(client.caller),
        Some(ServiceFault::ExecutionLost)
    );
    assert_eq!(
        observer.submit(&kernel, Op::Read { h: held, at: 0, len: 64 }),
        Reply::err(Error::Gone)
    );
    let (seen, after) = events(&kernel, &mut observer, cursor);
    retired(&seen, rd);
    p.event(
        &kernel,
        ExecutionEvent::Finished {
            invocation: read.id,
            queued_at: 0,
            result: Err(ServiceFault::ExecutionLost),
        },
    );
    assert_eq!(events(&kernel, &mut observer, after).0, vec![]);
}

struct Local {
    own: Cell<Rd>,
    child: Cell<Option<Rd>>,
}
impl Module for Local {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("value"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.own.set(rd);
        Ok(())
    }
}
impl Driver for Local {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }
    fn read(
        &self,
        ctx: &dyn Calls,
        _: u64,
        _: u64,
        _: usize,
    ) -> Reply<Vec<u8>> {
        let rd = self.own.get();
        assert_eq!(ctx.retire(Rd(0)), Err(Error::Denied));
        ctx.retire(rd).unwrap();
        ctx.retire(rd).unwrap();
        if let Some(child) = self.child.get() {
            let h = ctx.open(child, Rights::READ).unwrap();
            assert_eq!(
                ctx.submit(Op::Read { h, at: 0, len: 64 }),
                Reply::ok(Out::Bytes(b"last".to_vec()))
            );
            assert_eq!(
                ctx.submit(Op::Read { h, at: 0, len: 64 }),
                Reply::err(Error::Gone)
            );
            ctx.submit(Op::Close { h });
        }
        assert!(matches!(
            ctx.submit(Op::Info { rd }),
            Reply::Ready(Ok(Out::Info(_)))
        ));
        Reply::ok(b"last".to_vec())
    }
}

#[test]
fn local_retirement_is_deferred_and_nested_scopes_preserve_their_owner() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let parent =
        Rc::new(Local { own: Cell::new(Rd(0)), child: Cell::new(None) });
    let child =
        Rc::new(Local { own: Cell::new(Rd(0)), child: Cell::new(None) });
    for (name, provider) in
        [("parent", parent.clone()), ("child", child.clone())]
    {
        kernel.load(name, provider.clone(), vec![provider]).unwrap();
    }
    parent.child.set(Some(child.own.get()));
    let mut client = Client::new(&kernel);
    let rd = parent.own.get();
    let Reply::Ready(Ok(Out::Handle(h))) =
        client.submit(&kernel, Op::Open { rd, rights: Rights::READ })
    else {
        panic!("open")
    };
    assert_eq!(
        client.submit(&kernel, Op::Read { h, at: 0, len: 64 }),
        Reply::ok(Out::Bytes(b"last".to_vec()))
    );
    assert_eq!(
        client.submit(&kernel, Op::Read { h, at: 0, len: 64 }),
        Reply::err(Error::Gone)
    );
    assert_eq!(
        client.submit(&kernel, Op::Info { rd: child.own.get() }),
        Reply::err(Error::Invalid)
    );
}

fn settle(
    kernel: &Kernel,
    client: &mut Client,
    mut reply: Reply<Out>,
) -> Reply<Out> {
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    while let Reply::Pending(token) = reply {
        kernel.poll_workers(16);
        reply = client.submit(kernel, Op::Ask { token });
        assert!(std::time::Instant::now() < deadline, "executor progress");
        std::thread::yield_now();
    }
    reply
}

#[test]
fn hosted_owner_port_records_retirement_and_tears_down_its_dead_handle() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let endpoint = reovim_host::provider::owner(|| {
        let local =
            Rc::new(Local { own: Cell::new(Rd(0)), child: Cell::new(None) });
        reovim_kernel_interface::Booted {
            module: local.clone(),
            drivers: vec![local],
        }
    })
    .unwrap();
    let module = kernel.load_provider("hosted", 1, endpoint).unwrap();
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !kernel.provider_ready(module).unwrap() {
        kernel.poll_workers(16);
        assert!(std::time::Instant::now() < deadline, "start");
        std::thread::yield_now();
    }
    let mut client = Client::new(&kernel);
    let mut rd = Rd(0);
    for name in ["module", "hosted", "value"] {
        let answer =
            client.submit(&kernel, Op::Lookup { rd, name: name.into() });
        let Reply::Ready(Ok(Out::Rd(next))) =
            settle(&kernel, &mut client, answer)
        else {
            panic!("lookup")
        };
        rd = next;
    }
    let answer = client.submit(&kernel, Op::Open { rd, rights: Rights::READ });
    let Reply::Ready(Ok(Out::Handle(h))) = settle(&kernel, &mut client, answer)
    else {
        panic!("open")
    };
    let answer = client.submit(&kernel, Op::Read { h, at: 0, len: 64 });
    assert_eq!(
        settle(&kernel, &mut client, answer),
        Reply::ok(Out::Bytes(b"last".to_vec()))
    );
    assert_eq!(
        client.submit(&kernel, Op::Read { h, at: 0, len: 64 }),
        Reply::err(Error::Gone)
    );
    client.submit(&kernel, Op::Close { h });
    while kernel.workers_active() {
        kernel.poll_workers(16);
        assert!(std::time::Instant::now() < deadline, "close");
        std::thread::yield_now();
    }
    assert_eq!(kernel.unload("hosted"), Ok(()));
    while kernel.workers_active() {
        kernel.poll_workers(16);
        assert!(std::time::Instant::now() < deadline, "stop");
        std::thread::yield_now();
    }
}
