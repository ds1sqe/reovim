mod worker_schedules;
use worker_schedules::*;

#[test]
fn cleanup_close_survives_a_temporary_endpoint_refusal() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    p.refuse.store(true, Ordering::Release);
    assert_eq!(client.submit(&kernel, Op::Close { h }), Reply::ok(Out::Unit));
    kernel.poll_workers(16);
    p.refuse.store(false, Ordering::Release);
    kernel.poll_workers(16);
    let close = p.next();
    assert!(matches!(
        close.work,
        ProviderWork::Slot { op: Op::Close { h: Handle(11) }, .. }
    ));
    p.permit(&kernel, close.id);
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
}

#[test]
fn late_open_cleanup_keeps_its_handle_scope_among_other_watches() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let (mut a, mut b) = (Client::new(&kernel), Client::new(&kernel));
    let Reply::Pending(_) =
        a.submit(&kernel, Op::Open { rd, rights: Rights::READ })
    else {
        panic!("open")
    };
    let opening = p.next();
    p.permit(&kernel, opening.id);
    let hb = b.open(&kernel, &p, rd, 22);
    assert_eq!(
        b.submit(&kernel, Op::Watch { h: hb, on: true }),
        Reply::ok(Out::Unit)
    );
    kernel.poll_workers(16);
    let watch = p.next();
    assert_eq!(
        b.submit(&kernel, Op::Watch { h: hb, on: false }),
        Reply::ok(Out::Unit)
    );
    kernel.caller_end(a.caller);
    p.finish(&kernel, opening.id, Reply::ok(Out::Handle(Handle(11))));
    kernel.poll_workers(16);
    let close = p.next();
    assert!(matches!(
        close.work,
        ProviderWork::Slot { op: Op::Close { h: Handle(11) }, .. }
    ));
    p.permit(&kernel, close.id);
    assert_eq!(
        *p.call(&kernel, close.id, CallsRequest::Unregister(rd))
            .lock()
            .unwrap(),
        Some(Reply::err(Error::Busy))
    );
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
    p.permit(&kernel, watch.id);
    p.finish(&kernel, watch.id, Reply::ok(Out::Unit));
    let off = p.next();
    p.permit(&kernel, off.id);
    p.finish(&kernel, off.id, Reply::ok(Out::Unit));
    assert!(matches!(
        b.submit(&kernel, Op::Info { rd }),
        Reply::Ready(Ok(Out::Info(_)))
    ));
}

#[test]
fn every_open_reserves_close_under_full_slot_and_watch_pressure() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut clients: Vec<_> = (0..64).map(|_| Client::new(&kernel)).collect();
    let handles: Vec<_> = clients
        .iter_mut()
        .enumerate()
        .map(|(i, c)| c.open(&kernel, &p, rd, i as u64 + 100))
        .collect();
    for (c, h) in clients.iter_mut().zip(&handles) {
        assert_eq!(
            c.submit(&kernel, Op::Watch { h: *h, on: true }),
            Reply::ok(Out::Unit)
        );
        assert_eq!(
            c.submit(&kernel, Op::Watch { h: *h, on: false }),
            Reply::ok(Out::Unit)
        );
    }
    let reads: Vec<_> = clients
        .iter_mut()
        .zip(&handles)
        .take(18)
        .map(|(c, h)| c.read(&kernel, &p, *h).1)
        .collect();
    for (c, h) in clients.iter_mut().zip(&handles) {
        assert_eq!(
            c.submit(&kernel, Op::Close { h: *h }),
            Reply::ok(Out::Unit)
        );
    }
    let mut extra = Client::new(&kernel);
    assert!(matches!(
        extra.submit(&kernel, Op::Open { rd, rights: Rights::READ }),
        Reply::Ready(Err(Error::Busy | Error::NoSpace))
    ));
    for read in reads {
        p.finish(&kernel, read.id, Reply::err(Error::Cancelled));
    }
    let mut closed = std::collections::BTreeSet::new();
    for _ in 0..256 {
        kernel.poll_workers(16);
        let next = p.work.lock().unwrap().pop_front();
        let Some(work) = next else { break };
        if let ProviderWork::Slot { op: Op::Close { h }, .. } = work.work {
            assert!(closed.insert(h.0));
        }
        p.permit(&kernel, work.id);
        p.finish(&kernel, work.id, Reply::ok(Out::Unit));
    }
    assert_eq!(closed, (100..164).collect());
    assert_eq!(kernel.unload("p"), Ok(()));
}
