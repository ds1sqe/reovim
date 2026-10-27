//! Notifications come from real executor records, not a timer.
use super::*;
use alloc::vec;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Driver, Handle, Module, Rd, Token};
use std::rc::Rc;
use std::task::Wake;
use std::time::Duration;

struct Notice(SyncSender<()>);
impl Wake for Notice {
    fn wake(self: Arc<Self>) {
        let _ = self.0.try_send(());
    }
}

struct Pending;
impl Module for Pending {
    fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
        Ok(())
    }
}
impl Driver for Pending {
    fn read(&self, _: &dyn Calls, _: u64, _: u64, _: usize) -> Reply<Vec<u8>> {
        Reply::Pending(Token(77))
    }
}

fn next(endpoint: &dyn ExecutionOps, notices: &Receiver<()>) -> ExecutionEvent {
    loop {
        if let Some(event) = endpoint.try_next() {
            return event;
        }
        notices.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[test]
fn publication_and_continuation_wake_an_owner_then_pending_is_quiet() {
    let endpoint = owner(|| {
        let provider = Rc::new(Pending);
        Booted { module: provider.clone(), drivers: vec![provider] }
    })
    .unwrap();
    let (notice, notices) = sync_channel(1);
    endpoint.set_waker(Waker::from(Arc::new(Notice(notice))));
    endpoint
        .try_submit(Invocation {
            id: 1,
            chain: 0,
            depth: 0,
            work: ProviderWork::Start(Rd(42)),
        })
        .unwrap();
    let ExecutionEvent::Entering { reply, .. } = next(&*endpoint, &notices)
    else {
        panic!("entry permit")
    };
    reply.complete(Reply::ok(Out::Unit));
    let ExecutionEvent::Finished { result, .. } = next(&*endpoint, &notices)
    else {
        panic!("start completion")
    };
    assert_eq!(result, Ok(Reply::ok(Out::Unit)));
    while notices.try_recv().is_ok() {}
    endpoint
        .try_submit(Invocation {
            id: 2,
            chain: 1,
            depth: 1,
            work: ProviderWork::Slot {
                driver: DriverId(0),
                op: Op::Read { h: Handle(11), at: 0, len: 64 },
            },
        })
        .unwrap();
    let ExecutionEvent::Entering { reply, .. } = next(&*endpoint, &notices)
    else {
        panic!("slot permit")
    };
    reply.complete(Reply::ok(Out::Unit));
    let ExecutionEvent::Finished { result, .. } = next(&*endpoint, &notices)
    else {
        panic!("Pending publication")
    };
    assert_eq!(result, Ok(Reply::Pending(Token(77))));
    // Taking a record latches continuation even if the last notice coalesced.
    notices.try_recv().unwrap();
    assert!(endpoint.try_next().is_none());
    assert!(notices.try_recv().is_err());
    endpoint
        .try_submit(Invocation {
            id: 3,
            chain: 0,
            depth: 0,
            work: ProviderWork::Stop,
        })
        .unwrap();
    let ExecutionEvent::Entering { reply, .. } = next(&*endpoint, &notices)
    else {
        panic!("stop permit")
    };
    reply.complete(Reply::ok(Out::Unit));
    let ExecutionEvent::Finished { result, .. } = next(&*endpoint, &notices)
    else {
        panic!("drop acknowledgement")
    };
    assert_eq!(result, Ok(Reply::ok(Out::Unit)));
}
