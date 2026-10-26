//! A worker's scoped Calls port; only its chain's descendants are pumped.
use super::{MAX_PAYLOAD, Provider, Shared, lock, operation_bytes, run};
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use reovim_kernel_interface::execution::{
    CallsReply, CallsRequest, ExecutionEvent, Invocation,
};
use reovim_kernel_interface::{
    Calls, Decl, DriverId, Error, Flags, Handle, Kind, Op, Out, Outcome, Rd,
    Reply, Rights, Token,
};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

struct Response(SyncSender<Reply<Out>>);

impl CallsReply for Response {
    fn complete(self: Box<Self>, reply: Reply<Out>) {
        let _ = self.0.try_send(reply);
    }
}

pub(super) struct Port<'a> {
    shared: &'a Arc<Shared>,
    provider: &'a Provider,
    invocation: &'a Invocation,
}

impl Port<'_> {
    pub(super) const fn new<'a>(
        shared: &'a Arc<Shared>,
        provider: &'a Provider,
        invocation: &'a Invocation,
    ) -> Port<'a> {
        Port { shared, provider, invocation }
    }

    fn request(&self, request: CallsRequest) -> Reply<Out> {
        if !request_fits(&request) {
            return Reply::err(Error::NoSpace);
        }
        self.exchange(|reply| ExecutionEvent::Call {
            invocation: self.invocation.id,
            queued_at: crate::clock::now(),
            request,
            reply,
        })
    }

    pub(super) fn enter(&self) -> Reply<Out> {
        self.exchange(|reply| ExecutionEvent::Entering {
            invocation: self.invocation.id,
            queued_at: crate::clock::now(),
            reply,
        })
    }

    fn exchange(
        &self,
        event: impl FnOnce(Box<dyn CallsReply>) -> ExecutionEvent,
    ) -> Reply<Out> {
        let (sender, receiver) = sync_channel(1);
        let event = event(Box::new(Response(sender)));
        if self.shared.publish(event).is_err() {
            return Reply::err(Error::Closed);
        }
        wait_response(self, &receiver)
    }

    fn descendant(&self) -> bool {
        let mut queue = lock(&self.shared.queue);
        let at = queue.work.iter().position(|i| {
            i.chain == self.invocation.chain && i.depth > self.invocation.depth
        });
        let Some(invocation) = at.and_then(|at| queue.work.remove(at)) else {
            return false;
        };
        drop(queue);
        run(self.provider, self.shared, &invocation);
        true
    }

    fn unit(&self, request: CallsRequest) -> Result<(), Error> {
        match self.request(request) {
            Reply::Ready(Ok(Out::Unit)) => Ok(()),
            Reply::Ready(Err(error)) => Err(error),
            _ => Err(Error::Invalid),
        }
    }
}

impl Calls for Port<'_> {
    fn register(
        &self,
        driver: DriverId,
        parent: Rd,
        name: Option<&str>,
    ) -> Result<Rd, Error> {
        match self.request(CallsRequest::Register(
            driver,
            parent,
            name.map(str::to_owned),
        )) {
            Reply::Ready(Ok(Out::Rd(rd))) => Ok(rd),
            Reply::Ready(Err(error)) => Err(error),
            _ => Err(Error::Invalid),
        }
    }

    fn name(&self, rd: Rd, name: Option<&str>) -> Result<(), Error> {
        self.unit(CallsRequest::Name(rd, name.map(str::to_owned)))
    }

    fn report(&self, rd: Rd, flags: Flags, apis: &[Decl]) -> Result<(), Error> {
        self.unit(CallsRequest::Report(rd, flags, apis.to_vec()))
    }

    fn unregister(&self, rd: Rd) -> Result<(), Error> {
        self.unit(CallsRequest::Unregister(rd))
    }

    fn changed(&self, rd: Rd, kind: Kind) -> Result<(), Error> {
        self.unit(CallsRequest::Changed(rd, kind))
    }

    fn retire(&self, rd: Rd) -> Result<(), Error> {
        self.unit(CallsRequest::Retire(rd))
    }

    fn reserve(&self, token: Token) -> Result<(), Error> {
        self.unit(CallsRequest::Reserve(token))
    }

    fn done(&self, token: Token, outcome: Outcome) -> Result<(), Error> {
        self.unit(CallsRequest::Done(token, outcome))
    }

    fn open(&self, rd: Rd, rights: Rights) -> Result<Handle, Error> {
        match self.submit(Op::Open { rd, rights }) {
            Reply::Ready(Ok(Out::Handle(h))) => Ok(h),
            Reply::Ready(Err(error)) => Err(error),
            _ => Err(Error::Unsupported),
        }
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        self.request(CallsRequest::Submit(op))
    }
}

fn request_fits(request: &CallsRequest) -> bool {
    match request {
        CallsRequest::Submit(op) => operation_bytes(op).is_ok(),
        CallsRequest::Report(_, _, decls) => declarations_fit(decls),
        CallsRequest::Register(_, _, name) | CallsRequest::Name(_, name) => {
            name.as_ref().is_none_or(|name| name.len() <= 65536)
        }
        CallsRequest::Done(_, Ok(Out::Bytes(bytes))) => {
            bytes.len() <= MAX_PAYLOAD
        }
        _ => true,
    }
}

fn declarations_fit(decls: &[Decl]) -> bool {
    if decls.len() > 256 {
        return false;
    }
    let mut total = 0usize;
    for decl in decls {
        if decl.check().is_err() {
            return false;
        }
        total = total.saturating_add(decl.canonical().len());
        if total > 65536 {
            return false;
        }
    }
    true
}

fn wait_response(
    port: &Port<'_>,
    receiver: &Receiver<Reply<Out>>,
) -> Reply<Out> {
    loop {
        if let Ok(reply) = receiver.try_recv() {
            return reply;
        }
        if port.descendant() {
            continue;
        }
        if let Some(reply) = receive_response(receiver) {
            return reply;
        }
    }
}

fn receive_response(receiver: &Receiver<Reply<Out>>) -> Option<Reply<Out>> {
    match receiver.recv_timeout(Duration::from_millis(1)) {
        Ok(reply) => Some(reply),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Some(Reply::err(Error::Closed))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
    }
}
