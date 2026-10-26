mod worker_schedules;
use worker_schedules::*;

#[test]
fn parallel_sibling_early_done_survives_the_siblings_return() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let (mut a, mut b) = (Client::new(&kernel), Client::new(&kernel));
    let ha = a.open(&kernel, &p, rd, 11);
    let hb = b.open(&kernel, &p, rd, 22);
    let (token, ai) = a.read(&kernel, &p, ha);
    p.permit(&kernel, ai.id);
    assert_eq!(
        *p.call(&kernel, ai.id, CallsRequest::Reserve(Token(77)))
            .lock()
            .unwrap(),
        Some(Reply::ok(Out::Unit)),
    );
    let (_, bi) = b.read(&kernel, &p, hb);
    p.permit(&kernel, bi.id);
    assert_eq!(
        *p.call(
            &kernel,
            bi.id,
            CallsRequest::Done(
                Token(77),
                Ok(Out::Bytes(b"completed".to_vec()))
            )
        )
        .lock()
        .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    p.finish(&kernel, bi.id, Reply::ok(Out::Bytes(vec![])));
    p.finish(&kernel, ai.id, Reply::Pending(Token(77)));
    assert_eq!(
        a.submit(&kernel, Op::Ask { token }),
        Reply::ok(Out::Bytes(b"completed".to_vec()))
    );
}
