mod worker_schedules;
use worker_schedules::*;

#[test]
fn admitted_owner_root_blocks_a_cross_owner_cycle_before_entry() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p1, rd1) = provider(&kernel, "p1", Affinity::Owner);
    let (p2, rd2) = provider(&kernel, "p2", Affinity::Owner);
    let (mut x, mut y) = (Client::new(&kernel), Client::new(&kernel));
    let hx = x.open(&kernel, &p1, rd1, 11);
    let hy = y.open(&kernel, &p2, rd2, 22);
    let (_, xi) = x.read(&kernel, &p1, hx);
    p1.permit(&kernel, xi.id);
    let (_, yi) = y.read(&kernel, &p2, hy);
    // Y is admitted, but has not received its entry permit when X calls P2.
    let waiting = p1.call(
        &kernel,
        xi.id,
        CallsRequest::Submit(Op::Open { rd: rd2, rights: Rights::READ }),
    );
    assert!(waiting.lock().unwrap().is_none());
    p2.permit(&kernel, yi.id);
    let refused = p2.call(
        &kernel,
        yi.id,
        CallsRequest::Submit(Op::Open { rd: rd1, rights: Rights::READ }),
    );
    assert_eq!(*refused.lock().unwrap(), Some(Reply::err(Error::Busy)));
    assert!(p1.work.lock().unwrap().is_empty());
}
