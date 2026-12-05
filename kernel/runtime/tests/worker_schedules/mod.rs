// Executor events are advanced explicitly; no timing decides these schedules.
use std::collections::VecDeque;
pub use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub use reovim_kernel_interface::execution::{
    Affinity, CallsReply, CallsRequest, ExecutionEvent, ExecutionOps,
    Invocation, ProviderWork,
};
pub use reovim_kernel_interface::{
    Caller, DriverId, Error, Flags, Handle, Op, Out, Rd, Reply, Rights, Token,
};
pub use reovim_kernel_runtime::{Heap, Kernel, Limits};

pub type Answer = Arc<Mutex<Option<Reply<Out>>>>;
struct Response(Answer);
impl CallsReply for Response {
    fn complete(self: Box<Self>, answer: Reply<Out>) {
        assert!(self.0.lock().unwrap().replace(answer).is_none());
    }
}

pub struct Executor {
    affinity: Affinity,
    pub work: Mutex<VecDeque<Invocation>>,
    events: Mutex<VecDeque<ExecutionEvent>>,
    pub refuse: AtomicBool,
    pub notifier: Mutex<Option<std::task::Waker>>,
}

impl ExecutionOps for Executor {
    fn set_waker(&self, waker: std::task::Waker) {
        *self.notifier.lock().unwrap() = Some(waker.clone());
        waker.wake_by_ref();
    }
    fn affinity(&self) -> Affinity {
        self.affinity
    }
    fn try_submit(&self, work: Invocation) -> Result<bool, Error> {
        if self.refuse.load(Ordering::Acquire) {
            return Err(Error::Busy);
        }
        self.work.lock().unwrap().push_back(work);
        Ok(true)
    }
    fn try_next(&self) -> Option<ExecutionEvent> {
        self.events.lock().unwrap().pop_front()
    }
}

impl Executor {
    pub fn next(&self) -> Invocation {
        self.work.lock().unwrap().pop_front().expect("admitted work")
    }
    pub fn queue(&self, event: ExecutionEvent) {
        self.events.lock().unwrap().push_back(event);
        if let Some(waker) = self.notifier.lock().unwrap().as_ref() {
            waker.wake_by_ref();
        }
    }
    pub fn event(&self, kernel: &Kernel, event: ExecutionEvent) {
        self.queue(event);
        kernel.poll_workers(16);
    }
    pub fn enter(&self, kernel: &Kernel, invocation: u64) -> Reply<Out> {
        let answer = Arc::new(Mutex::new(None));
        self.event(
            kernel,
            ExecutionEvent::Entering {
                invocation,
                queued_at: 0,
                reply: Box::new(Response(answer.clone())),
            },
        );
        answer.lock().unwrap().take().expect("enter answer")
    }
    pub fn permit(&self, kernel: &Kernel, invocation: u64) {
        assert_eq!(self.enter(kernel, invocation), Reply::ok(Out::Unit));
    }
    pub fn call(
        &self,
        kernel: &Kernel,
        invocation: u64,
        request: CallsRequest,
    ) -> Answer {
        let answer = Arc::new(Mutex::new(None));
        self.event(
            kernel,
            ExecutionEvent::Call {
                invocation,
                queued_at: 0,
                request,
                reply: Box::new(Response(answer.clone())),
            },
        );
        answer
    }
    pub fn finish(&self, kernel: &Kernel, invocation: u64, reply: Reply<Out>) {
        self.event(
            kernel,
            ExecutionEvent::Finished {
                invocation,
                queued_at: 0,
                result: Ok(reply),
            },
        );
    }
}

pub fn provider(
    kernel: &Kernel,
    name: &str,
    affinity: Affinity,
) -> (Arc<Executor>, Rd) {
    let executor = Arc::new(Executor {
        affinity,
        work: Mutex::new(VecDeque::new()),
        events: Mutex::new(VecDeque::new()),
        refuse: AtomicBool::new(false),
        notifier: Mutex::new(None),
    });
    let module = kernel.load_provider(name, 1, executor.clone()).unwrap();
    let start = executor.next();
    let ProviderWork::Start(home) = start.work else { panic!("start") };
    executor.permit(kernel, start.id);
    let rd = executor.call(
        kernel,
        start.id,
        CallsRequest::Register(DriverId(0), home, Some("value".into())),
    );
    let Some(Reply::Ready(Ok(Out::Rd(rd)))) = *rd.lock().unwrap() else {
        panic!("registration")
    };
    assert_eq!(
        *executor
            .call(
                kernel,
                start.id,
                CallsRequest::Report(rd, Flags::READ, vec![])
            )
            .lock()
            .unwrap(),
        Some(Reply::ok(Out::Unit))
    );
    executor.finish(kernel, start.id, Reply::ok(Out::Unit));
    assert_eq!(kernel.provider_ready(module), Ok(true));
    (executor, rd)
}

pub struct Client {
    pub caller: Caller,
    seq: u64,
}
impl Client {
    pub fn new(kernel: &Kernel) -> Self {
        Self { caller: kernel.caller_new(), seq: 0 }
    }
    pub fn submit(&mut self, kernel: &Kernel, op: Op) -> Reply<Out> {
        self.seq += 1;
        kernel.submit(self.caller, self.seq, op)
    }
    pub fn open(
        &mut self,
        kernel: &Kernel,
        executor: &Executor,
        rd: Rd,
        cookie: u64,
    ) -> Handle {
        let Reply::Pending(token) =
            self.submit(kernel, Op::Open { rd, rights: Rights::READ })
        else {
            panic!("open")
        };
        let invocation = executor.next();
        executor.permit(kernel, invocation.id);
        executor.finish(
            kernel,
            invocation.id,
            Reply::ok(Out::Handle(Handle(cookie))),
        );
        let Reply::Ready(Ok(Out::Handle(h))) =
            self.submit(kernel, Op::Ask { token })
        else {
            panic!("open outcome")
        };
        h
    }
    pub fn read(
        &mut self,
        kernel: &Kernel,
        executor: &Executor,
        h: Handle,
    ) -> (Token, Invocation) {
        let Reply::Pending(token) =
            self.submit(kernel, Op::Read { h, at: 0, len: 64 })
        else {
            panic!("read")
        };
        (token, executor.next())
    }
}
