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

#[test]
fn every_admitted_owner_blocker_participates_beyond_the_host_root_cap() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p1, rd1) = provider(&kernel, "p1", Affinity::Owner);
    let (p2, rd2) = provider(&kernel, "p2", Affinity::Owner);
    // This adapter admits four roots, beyond the hosted adapter's two.
    let mut roots: Vec<_> = (0..4).map(|_| Client::new(&kernel)).collect();
    let handles: Vec<_> = roots
        .iter_mut()
        .enumerate()
        .map(|(i, c)| c.open(&kernel, &p1, rd1, 100 + i as u64))
        .collect();
    let admitted: Vec<_> = roots
        .iter_mut()
        .zip(handles)
        .map(|(c, h)| c.read(&kernel, &p1, h).1)
        .collect();
    // A later admitted root runs while lower-id roots await their permits.
    let x = admitted.last().unwrap();
    p1.permit(&kernel, x.id);
    let mut y = Client::new(&kernel);
    let hy = y.open(&kernel, &p2, rd2, 200);
    let (_, yi) = y.read(&kernel, &p2, hy);
    p2.permit(&kernel, yi.id);
    let waiting = p1.call(
        &kernel,
        x.id,
        CallsRequest::Submit(Op::Open { rd: rd2, rights: Rights::READ }),
    );
    assert!(waiting.lock().unwrap().is_none());
    let refused = p2.call(
        &kernel,
        yi.id,
        CallsRequest::Submit(Op::Open { rd: rd1, rights: Rights::READ }),
    );
    assert_eq!(*refused.lock().unwrap(), Some(Reply::err(Error::Busy)));
    assert!(p1.work.lock().unwrap().is_empty());
}
