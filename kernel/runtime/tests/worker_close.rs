mod worker_schedules;
use worker_schedules::*;

#[test]
fn returned_pending_does_not_hold_the_cookie_against_close() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Owner);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (token, invocation) = client.read(&kernel, &p, h);
    p.permit(&kernel, invocation.id);
    p.finish(&kernel, invocation.id, Reply::Pending(Token(77)));
    assert_eq!(client.submit(&kernel, Op::Close { h }), Reply::ok(Out::Unit));
    kernel.poll_workers(16);
    let close = p.next();
    assert!(matches!(
        close.work,
        ProviderWork::Slot { op: Op::Close { h: Handle(11) }, .. }
    ));
    p.permit(&kernel, close.id);
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
    assert_eq!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::err(Error::Cancelled)
    );
    assert_eq!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::err(Error::Invalid)
    );
}

#[test]
fn returned_pending_needs_no_periodic_owner_poll() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Owner);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (_, invocation) = client.read(&kernel, &p, h);
    p.permit(&kernel, invocation.id);
    p.finish(&kernel, invocation.id, Reply::Pending(Token(77)));
    assert!(!kernel.workers_active());
}

#[test]
fn provider_done_wins_close_without_cancelling_an_alias_cookie() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let (mut a, mut b) = (Client::new(&kernel), Client::new(&kernel));
    let ha = a.open(&kernel, &p, rd, 11);
    let hb = b.open(&kernel, &p, rd, 11);
    let (ta, ai) = a.read(&kernel, &p, ha);
    p.permit(&kernel, ai.id);
    p.finish(&kernel, ai.id, Reply::Pending(Token(77)));
    let (tb, bi) = b.read(&kernel, &p, hb);
    p.permit(&kernel, bi.id);
    p.finish(&kernel, bi.id, Reply::Pending(Token(88)));
    assert_eq!(a.submit(&kernel, Op::Close { h: ha }), Reply::ok(Out::Unit));
    kernel.poll_workers(16);
    let close = p.next();
    p.permit(&kernel, close.id);
    assert_eq!(
        *p.call(
            &kernel,
            close.id,
            CallsRequest::Done(Token(77), Ok(Out::Bytes(b"won".to_vec())))
        )
        .lock()
        .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
    assert_eq!(
        a.submit(&kernel, Op::Ask { token: ta }),
        Reply::ok(Out::Bytes(b"won".to_vec()))
    );
    assert_eq!(
        a.submit(&kernel, Op::Ask { token: ta }),
        Reply::err(Error::Invalid)
    );
    assert_eq!(b.submit(&kernel, Op::Ask { token: tb }), Reply::Pending(tb));
    assert_eq!(b.submit(&kernel, Op::Close { h: hb }), Reply::ok(Out::Unit));
    kernel.poll_workers(16);
    let close = p.next();
    p.permit(&kernel, close.id);
    p.finish(&kernel, close.id, Reply::ok(Out::Unit));
    assert_eq!(
        b.submit(&kernel, Op::Ask { token: tb }),
        Reply::err(Error::Cancelled)
    );
}
