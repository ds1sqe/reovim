//! Worker notices share the server's bounded wait, with no idle tick.
use super::*;
use reovim_kernel_interface::Token;
use reovim_kernel_interface::execution::{
    CallsReply, CallsRequest, ExecutionEvent,
};

use crate::worker_schedule as schedule;

struct Acknowledged(SyncSender<Reply<Out>>);
impl CallsReply for Acknowledged {
    fn complete(self: Box<Self>, reply: Reply<Out>) {
        self.0.try_send(reply).unwrap();
    }
}

#[test]
fn worker_notice_latches_coalesces_and_recovers_from_a_full_mailbox() {
    let (send, receive) = sync_channel(1);
    let (waker, pending) = worker_waker(&send, None);
    send.try_send(Inbound::WorkerReady).unwrap();
    waker.wake_by_ref();
    assert!(!pending.load(Ordering::Acquire));
    assert!(matches!(receive.recv().unwrap(), Inbound::WorkerReady));
    waker.wake_by_ref();
    waker.wake_by_ref();
    assert!(pending.load(Ordering::Acquire));
    assert!(matches!(receive.recv().unwrap(), Inbound::WorkerReady));
    assert!(receive.try_recv().is_err());
    pending.store(false, Ordering::Release);
    waker.wake_by_ref();
    assert!(matches!(receive.recv().unwrap(), Inbound::WorkerReady));
}

#[test]
fn pending_completion_wakes_the_server_without_idle_returns() {
    let (ready, when_ready) = sync_channel(1);
    let (finished, when_finished) = sync_channel(1);
    let owner = thread::spawn(move || pending_owner(&ready, &finished));
    let (worker, invocation) =
        when_ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let (answer, answered) = sync_channel(1);
    worker.queue(ExecutionEvent::Call {
        invocation,
        queued_at: 0,
        request: CallsRequest::Done(
            Token(77),
            Ok(Out::Bytes(b"completed".to_vec())),
        ),
        reply: Box::new(Acknowledged(answer)),
    });
    assert_eq!(
        answered.recv_timeout(Duration::from_secs(5)).unwrap(),
        Reply::ok(Out::Unit)
    );
    assert_eq!(
        when_finished.recv_timeout(Duration::from_secs(5)).unwrap(),
        (Reply::ok(Out::Bytes(b"completed".to_vec())), 0)
    );
    owner.join().unwrap();
}

fn pending_owner(
    ready: &SyncSender<(Arc<schedule::Executor>, u64)>,
    finished: &SyncSender<(Reply<Out>, usize)>,
) {
    let kernel = schedule::Kernel::new(
        clock::now,
        schedule::Heap::default,
        schedule::Limits::default(),
    );
    let (_, mut links) = super::tests::mailbox(64, &kernel);
    let (worker, rd) =
        schedule::provider(&kernel, "p", schedule::Affinity::Parallel);
    let (mut a, mut b) =
        (schedule::Client::new(&kernel), schedule::Client::new(&kernel));
    let ha = a.open(&kernel, &worker, rd, 11);
    let hb = b.open(&kernel, &worker, rd, 22);
    let (token, ai) = a.read(&kernel, &worker, ha);
    worker.permit(&kernel, ai.id);
    worker.finish(&kernel, ai.id, Reply::Pending(Token(77)));
    let (_, bi) = b.read(&kernel, &worker, hb);
    worker.permit(&kernel, bi.id);
    while links.step(&kernel, Some(Duration::ZERO)) {}
    // The sibling is gated outside Runtime. Only its later event wakes us.
    ready.send((worker.clone(), bi.id)).unwrap();
    let mut idle_returns = 0;
    let answer = loop {
        let reply = a.submit(&kernel, Op::Ask { token });
        if !matches!(reply, Reply::Pending(_)) {
            break reply;
        }
        if !links.step(&kernel, None) {
            idle_returns += 1;
        }
    };
    worker.finish(&kernel, bi.id, Reply::ok(Out::Bytes(vec![])));
    finished.send((answer, idle_returns)).unwrap();
}

#[test]
fn bare_composition_binds_pending_workers_before_the_terminal_wait() {
    let kernel = schedule::Kernel::new(
        clock::now,
        schedule::Heap::default,
        schedule::Limits::default(),
    );
    let socket = std::env::temp_dir()
        .join(format!("reovim-bare-worker-{}.sock", std::process::id()));
    let (notifier, _waiting) = wake::pair().unwrap();
    // This is tui::bare's composition: Links forwards to the TUI host wake.
    let mut links =
        Links::listen(socket.to_str().unwrap(), Some(notifier), &kernel)
            .unwrap_or_else(|error| panic!("{error}"));
    let (worker, rd) =
        schedule::provider(&kernel, "p", schedule::Affinity::Parallel);
    assert!(worker.notifier.lock().unwrap().is_some());
    let (mut a, mut b) =
        (schedule::Client::new(&kernel), schedule::Client::new(&kernel));
    let ha = a.open(&kernel, &worker, rd, 11);
    let hb = b.open(&kernel, &worker, rd, 22);
    let (token, ai) = a.read(&kernel, &worker, ha);
    worker.permit(&kernel, ai.id);
    worker.finish(&kernel, ai.id, Reply::Pending(Token(77)));
    let (_, bi) = b.read(&kernel, &worker, hb);
    worker.permit(&kernel, bi.id);
    while links.step(&kernel, Some(Duration::ZERO)) {}
    assert!(!links.has_message());
    let (answer, answered) = sync_channel(1);
    worker.queue(ExecutionEvent::Call {
        invocation: bi.id,
        queued_at: 0,
        request: CallsRequest::Done(
            Token(77),
            Ok(Out::Bytes(b"completed".to_vec())),
        ),
        reply: Box::new(Acknowledged(answer)),
    });
    // No socket request or keyboard event was needed to latch this notice.
    assert!(links.has_message());
    assert!(links.step(&kernel, Some(Duration::ZERO)));
    assert_eq!(answered.try_recv().unwrap(), Reply::ok(Out::Unit));
    assert_eq!(
        a.submit(&kernel, Op::Ask { token }),
        Reply::ok(Out::Bytes(b"completed".to_vec()))
    );
    worker.finish(&kernel, bi.id, Reply::ok(Out::Bytes(vec![])));
}

/// A close is only noted in the turn that asks for it. The next look hands
/// it to the provider, and no wake tells of it.
#[test]
fn the_server_hands_on_what_its_last_turn_left_before_it_sleeps() {
    let kernel = schedule::Kernel::new(
        clock::now,
        schedule::Heap::default,
        schedule::Limits::default(),
    );
    let (_, mut links) = super::tests::mailbox(64, &kernel);
    let (worker, rd) =
        schedule::provider(&kernel, "p", schedule::Affinity::Parallel);
    let mut client = schedule::Client::new(&kernel);
    let h = client.open(&kernel, &worker, rd, 11);
    while links.step(&kernel, Some(Duration::ZERO)) {}
    // Without a sender a wait ends at once, and says so.
    let (sender, mut waiting) = wake::pair().unwrap();
    drop(sender);
    let slept = Err(reovim_host::Error::Io);
    assert_eq!(links.wait_for_work(&kernel, &mut waiting), slept);
    // The Client has its answer, so it does not come back to ask.
    let closed = client.submit(&kernel, Op::Close { h });
    assert_eq!(closed, Reply::ok(Out::Unit));
    assert!(worker.work.lock().unwrap().is_empty());
    assert_eq!(links.wait_for_work(&kernel, &mut waiting), Ok(()));
    assert!(matches!(
        worker.next().work,
        schedule::ProviderWork::Slot { op: Op::Close { .. }, .. }
    ));
    assert_eq!(links.wait_for_work(&kernel, &mut waiting), slept);
}
