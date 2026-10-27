//! Local transport admits bytes separately from bounded owner turns.

use super::*;
use crate::worker_schedule as schedule;
use reovim_kernel_interface::wire::{self, Message};
use schedule::{CallsReply, ExecutionEvent, Op, Out, Reply};

struct Response(schedule::Answer);

impl CallsReply for Response {
    fn complete(self: Box<Self>, reply: Reply<Out>) {
        *self.0.lock().unwrap() = Some(reply);
    }
}

#[test]
fn owned_local_admission_runs_no_work_and_receive_services_one_metadata_turn() {
    let kernel = Rc::new(Kernel::new(
        clock::now,
        schedule::Heap::default,
        schedule::Limits::default(),
    ));
    let (worker, rd) =
        schedule::provider(&kernel, "local", schedule::Affinity::Owner);
    let mut caller = schedule::Client::new(&kernel);
    let h = caller.open(&kernel, &worker, rd, 7);
    let (token, invocation) = caller.read(&kernel, &worker, h);
    let entered = std::sync::Arc::new(std::sync::Mutex::new(None));
    worker.queue(ExecutionEvent::Entering {
        invocation: invocation.id,
        queued_at: 0,
        reply: Box::new(Response(entered.clone())),
    });
    worker.queue(ExecutionEvent::Finished {
        invocation: invocation.id,
        queued_at: 0,
        result: Ok(Reply::ok(Out::Bytes(b"finished".to_vec()))),
    });
    let mut local = Local {
        kernel: kernel.clone(),
        connection: Connection::new(),
        files: Files { wake: None },
        links: None,
        queued: None,
    };
    let bytes = wire::encode(
        0,
        &Message::Connect { credential: Vec::new(), session: None },
    );
    local.send_owned(bytes.clone()).unwrap();
    assert_eq!(*entered.lock().unwrap(), None, "send did no metadata work");
    assert_eq!(local.send_owned(bytes), Err(Error::Busy.into()));
    assert_eq!(local.try_receive(), Ok(None));
    assert_eq!(*entered.lock().unwrap(), Some(Reply::ok(Out::Unit)));
    assert_eq!(
        caller.submit(&kernel, Op::Ask { token }),
        Reply::Pending(token)
    );
    assert_eq!(local.try_receive(), Ok(None));
    assert_eq!(
        caller.submit(&kernel, Op::Ask { token }),
        Reply::ok(Out::Bytes(b"finished".to_vec()))
    );
    let answer = local.try_receive().unwrap().expect("Connect reply");
    assert!(matches!(
        wire::decode(&answer),
        Some((0, Message::Reply(Reply::Ready(Ok(Out::Rds(_))))))
    ));
    assert_eq!(local.try_receive(), Ok(None));
}
