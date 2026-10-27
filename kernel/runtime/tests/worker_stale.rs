mod worker_schedules;
use worker_schedules::*;

#[test]
fn stale_done_is_invalid_and_does_not_poison_a_later_pending() {
    let kernel = Kernel::new(|| 1, Heap::default, Limits::default());
    let (p, rd) = provider(&kernel, "p", Affinity::Parallel);
    let mut client = Client::new(&kernel);
    let h = client.open(&kernel, &p, rd, 11);
    let (_, first) = client.read(&kernel, &p, h);
    p.permit(&kernel, first.id);
    p.finish(&kernel, first.id, Reply::Pending(Token(77)));
    let (second_token, second) = client.read(&kernel, &p, h);
    p.permit(&kernel, second.id);
    let done = p.call(
        &kernel,
        second.id,
        CallsRequest::Done(Token(77), Ok(Out::Bytes(vec![]))),
    );
    assert_eq!(*done.lock().unwrap(), Some(Reply::ok(Out::Unit)));
    let stale = p.call(
        &kernel,
        second.id,
        CallsRequest::Done(Token(77), Ok(Out::Bytes(vec![]))),
    );
    assert_eq!(*stale.lock().unwrap(), Some(Reply::err(Error::Invalid)));
    let unknown = p.call(
        &kernel,
        second.id,
        CallsRequest::Done(Token(1234), Ok(Out::Bytes(vec![]))),
    );
    assert_eq!(*unknown.lock().unwrap(), Some(Reply::err(Error::Invalid)));
    assert_eq!(
        *p.call(&kernel, second.id, CallsRequest::Reserve(Token(77)))
            .lock()
            .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    assert_eq!(
        *p.call(&kernel, second.id, CallsRequest::Reserve(Token(88)))
            .lock()
            .unwrap(),
        Some(Reply::err(Error::NoSpace))
    );
    p.finish(&kernel, second.id, Reply::Pending(Token(77)));
    // The rejected stale/unknown outcomes did not complete the reused token.
    assert_eq!(
        client.submit(&kernel, Op::Ask { token: second_token }),
        Reply::Pending(second_token)
    );
    let (token, third) = client.read(&kernel, &p, h);
    p.permit(&kernel, third.id);
    assert_eq!(
        *p.call(
            &kernel,
            third.id,
            CallsRequest::Done(Token(77), Ok(Out::Bytes(b"new".to_vec())))
        )
        .lock()
        .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    assert_eq!(
        client.submit(&kernel, Op::Ask { token: second_token }),
        Reply::ok(Out::Bytes(b"new".to_vec()))
    );
    p.finish(&kernel, third.id, Reply::ok(Out::Bytes(vec![])));
    assert!(matches!(
        client.submit(&kernel, Op::Ask { token }),
        Reply::Ready(Ok(_))
    ));
}
