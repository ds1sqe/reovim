mod worker_schedules;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::task::{Wake, Waker};
use worker_schedules::*;

struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn scheduler_binding_reaches_current_and_later_provider_incarnations() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (first, first_rd) = provider(&kernel, "first", Affinity::Owner);
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    kernel.set_worker_waker(&waker).unwrap();
    let before = count.0.load(Ordering::Acquire);
    let (later, later_rd) = provider(&kernel, "later", Affinity::Parallel);
    assert!(count.0.load(Ordering::Acquire) > before);
    for (p, rd) in [(first, first_rd), (later, later_rd)] {
        assert!(p.notifier.lock().unwrap().as_ref().unwrap().will_wake(&waker));
        let mut client = Client::new(&kernel);
        let h = client.open(&kernel, &p, rd, 11);
        let (token, read) = client.read(&kernel, &p, h);
        p.permit(&kernel, read.id);
        p.finish(&kernel, read.id, Reply::ok(Out::Bytes(b"awake".to_vec())));
        assert_eq!(
            client.submit(&kernel, Op::Ask { token }),
            Reply::ok(Out::Bytes(b"awake".to_vec()))
        );
    }
    assert_eq!(kernel.set_worker_waker(&waker), Ok(()));
    let other = Waker::from(Arc::new(Count(AtomicUsize::new(0))));
    assert_eq!(kernel.set_worker_waker(&other), Err(Error::Busy));
}

#[test]
fn a_poll_slice_renotifies_for_an_unpublished_cleanup_record() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let a = client.open(&kernel, &p, rd, 11);
    let b = client.open(&kernel, &p, rd, 22);
    let count = Arc::new(Count(AtomicUsize::new(0)));
    kernel.set_worker_waker(&Waker::from(count.clone())).unwrap();
    client.submit(&kernel, Op::Close { h: a });
    client.submit(&kernel, Op::Close { h: b });
    count.0.store(0, Ordering::Release);
    kernel.poll_workers(1);
    assert!(count.0.load(Ordering::Acquire) > 0);
    let first = p.next();
    assert!(matches!(
        first.work,
        ProviderWork::Slot { op: Op::Close { h: Handle(11) }, .. }
    ));
    kernel.poll_workers(1);
    let second = p.next();
    assert!(matches!(
        second.work,
        ProviderWork::Slot { op: Op::Close { h: Handle(22) }, .. }
    ));
}

#[test]
fn a_poll_slice_renotifies_for_a_ready_parked_response() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let (q, source) = provider(&kernel, "q", Affinity::Owner);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (_, read) = client.read(&kernel, &p, h);
    p.permit(&kernel, read.id);
    let parked = p.call(
        &kernel,
        read.id,
        CallsRequest::Submit(Op::Open { rd: source, rights: Rights::READ }),
    );
    assert!(parked.lock().unwrap().is_none());
    let child = q.next();
    q.permit(&kernel, child.id);
    let count = Arc::new(Count(AtomicUsize::new(0)));
    kernel.set_worker_waker(&Waker::from(count.clone())).unwrap();
    q.queue(ExecutionEvent::Finished {
        invocation: child.id,
        queued_at: 0,
        result: Ok(Reply::ok(Out::Handle(Handle(22)))),
    });
    count.0.store(0, Ordering::Release);
    assert_eq!(kernel.poll_workers(1), 1);
    assert!(count.0.load(Ordering::Acquire) > 0);
    kernel.poll_workers(1);
    assert!(matches!(
        *parked.lock().unwrap(),
        Some(Reply::Ready(Ok(Out::Handle(_))))
    ));
}

#[test]
fn a_dormant_pending_reply_does_not_rearm_the_owner() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (_, read) = client.read(&kernel, &p, h);
    p.permit(&kernel, read.id);
    p.finish(&kernel, read.id, Reply::Pending(Token(77)));
    let count = Arc::new(Count(AtomicUsize::new(0)));
    kernel.set_worker_waker(&Waker::from(count.clone())).unwrap();
    count.0.store(0, Ordering::Release);
    assert_eq!(kernel.poll_workers(1), 0);
    assert_eq!(count.0.load(Ordering::Acquire), 0);
}
