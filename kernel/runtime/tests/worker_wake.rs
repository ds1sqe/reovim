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
