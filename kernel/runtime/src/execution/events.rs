//! Scoped gate records, completion publication and lifecycle retirement.
use super::Context;
use super::provider::{
    Entry, Link, Parked, Reservation, Status, control, release_dependency,
};
use crate::Kernel;
use alloc::boxed::Box;
use alloc::vec::Vec;
use reovim_kernel_interface::execution::{
    CallsReply, CallsRequest, ExecutionEvent, ProviderWork, ServiceFault,
};
use reovim_kernel_interface::{
    Caller, Calls, Error, ModuleId, Op, Out, Outcome, Rd, Reply, Token,
};

fn worker_permit(kernel: &Kernel, link: &Link, id: u64) -> Reply<Out> {
    let mut entries = link.entries.borrow_mut();
    let Some(entry) = entries.get_mut(&id) else {
        return Reply::err(Error::Invalid);
    };
    if entry.entered {
        return Reply::err(Error::Invalid);
    }
    let enabled = !matches!(entry.invocation.work, ProviderWork::Slot { .. })
        || link.status.get() == Status::Ready;
    let valid = control(&entry.invocation.work)
        || (enabled
            && permit_valid(
                kernel,
                &Context {
                    handle: if matches!(
                        entry.invocation.work,
                        ProviderWork::Slot { op: Op::Open { .. }, .. }
                    ) {
                        None
                    } else {
                        entry.context.handle
                    },
                    ..entry.context
                },
            )
            && opening_live(
                kernel,
                link.module.get(),
                id,
                &entry.invocation.work,
            ));
    if !valid {
        return Reply::err(Error::Cancelled);
    }
    entry.entered = true;
    Reply::ok(Out::Unit)
}

fn opening_live(
    kernel: &Kernel,
    module: Option<ModuleId>,
    id: u64,
    work: &ProviderWork,
) -> bool {
    if !matches!(work, ProviderWork::Slot { op: Op::Open { .. }, .. }) {
        return true;
    }
    let Some(module) = module else { return false };
    let s = kernel.state.borrow();
    s.pending.cookie_of(module, id).is_some_and(|h| s.handles.contains_key(&h))
}

fn permit_valid(kernel: &Kernel, context: &Context) -> bool {
    let s = kernel.state.borrow();
    if context.caller.is_some_and(|caller| !s.callers.contains_key(&caller)) {
        return false;
    }
    if context.rd.is_some_and(|rd| !s.table.exists(rd)) {
        return false;
    }
    let Some(h) = context.handle else { return true };
    s.handles.get(&h).is_some_and(|slot| {
        Some(slot.caller) == context.caller && !slot.opening
    })
}

pub(super) fn worker_event(
    kernel: &Kernel,
    link: &Link,
    event: ExecutionEvent,
) {
    kernel.refresh();
    let queued_at = match &event {
        ExecutionEvent::Entering { queued_at, .. }
        | ExecutionEvent::Call { queued_at, .. }
        | ExecutionEvent::Finished { queued_at, .. } => *queued_at,
    };
    let began = kernel.logs(crate::log::DEBUG).then(|| kernel.now());
    worker_event_inner(kernel, link, event);
    if let Some(began) = began {
        let queue = began.saturating_sub(queued_at);
        let held = kernel.now().saturating_sub(began);
        kernel.say(crate::log::DEBUG, || {
            alloc::format!("worker gate queue_ns={queue} hold_ns={held}")
        });
    }
}

fn worker_event_inner(kernel: &Kernel, link: &Link, event: ExecutionEvent) {
    match event {
        ExecutionEvent::Entering { invocation, reply, .. } => {
            reply.complete(worker_permit(kernel, link, invocation));
        }
        ExecutionEvent::Call { invocation, request, reply, .. } => {
            let entry =
                link.entries.borrow().get(&invocation).map(|e| e.context);
            let Some(context) = entry else {
                reply.complete(Reply::err(Error::Invalid));
                return;
            };
            let before = kernel
                .workers
                .context
                .replace(Context { caller: None, ..context });
            let depth_before = kernel.depth.replace(context.depth);
            let answer = worker_call(kernel, link, invocation, request);
            kernel.depth.set(depth_before);
            kernel.workers.context.set(before);
            answer_worker_call(kernel, link, invocation, answer, reply);
        }
        ExecutionEvent::Finished { invocation, result, .. } => {
            worker_finished(kernel, link, invocation, result);
        }
    }
}

fn answer_worker_call(
    kernel: &Kernel,
    link: &Link,
    invocation: u64,
    answer: Reply<Out>,
    reply: Box<dyn CallsReply>,
) {
    let Reply::Pending(token) = answer else {
        reply.complete(answer);
        return;
    };
    let Some(module) = link.module.get() else {
        reply.complete(Reply::err(Error::Invalid));
        return;
    };
    let caller = kernel.state.borrow().modules[module.0 as usize].caller;
    let mut entries = link.entries.borrow_mut();
    let Some(entry) = entries.get_mut(&invocation) else {
        drop(entries);
        reply.complete(Reply::err(Error::Invalid));
        return;
    };
    entry.parked = Some(Parked { token, caller, reply });
}

pub(super) fn ready_parked(
    kernel: &Kernel,
    link: &Link,
) -> Option<(u64, Caller, Token)> {
    link.entries.borrow().iter().find_map(|(id, entry)| {
        entry
            .parked
            .as_ref()
            .filter(|parked| {
                !kernel.state.borrow().pending.waiting(parked.token)
            })
            .map(|parked| (*id, parked.caller, parked.token))
    })
}

pub(super) fn resume_parked(kernel: &Kernel, link: &Link) -> bool {
    let Some((id, caller, token)) = ready_parked(kernel, link) else {
        return false;
    };
    let answer = kernel
        .state
        .borrow_mut()
        .pending
        .ask(caller, token)
        .unwrap_or_else(Reply::err);
    if matches!(answer, Reply::Pending(_)) {
        return false;
    }
    let parked =
        link.entries.borrow_mut().get_mut(&id).and_then(|e| e.parked.take());
    if let Some(parked) = parked {
        parked.reply.complete(answer);
    }
    true
}

fn worker_call(
    kernel: &Kernel,
    link: &Link,
    id: u64,
    request: CallsRequest,
) -> Reply<Out> {
    let Some(module) = link.module.get() else {
        return Reply::err(Error::Invalid);
    };
    let ctx = kernel.calls(module);
    let result = match request {
        CallsRequest::Register(driver, parent, name) => {
            return ctx
                .register(driver, parent, name.as_deref())
                .map(Out::Rd)
                .into();
        }
        CallsRequest::Name(rd, name) => ctx.name(rd, name.as_deref()),
        CallsRequest::Report(rd, flags, apis) => ctx.report(rd, flags, &apis),
        CallsRequest::Unregister(rd) => {
            unregister(&ctx, kernel.workers.context.get().rd, rd)
        }
        CallsRequest::Changed(rd, kind) => ctx.changed(rd, kind),
        CallsRequest::Retire(rd) => record_retirement(link, id, &ctx, rd),
        CallsRequest::Reserve(token) => reserve_token(link, id, token),
        CallsRequest::Done(token, outcome) => {
            worker_done(kernel, link, token, outcome)
        }
        CallsRequest::Submit(op) => return ctx.submit(op),
    };
    result.map(|()| Out::Unit).into()
}

fn unregister(
    ctx: &dyn Calls,
    served: Option<Rd>,
    rd: Rd,
) -> Result<(), Error> {
    if served == Some(rd) {
        return Err(Error::Busy);
    }
    ctx.unregister(rd)
}

fn record_retirement(
    link: &Link,
    id: u64,
    ctx: &dyn Calls,
    rd: Rd,
) -> Result<(), Error> {
    let mut entries = link.entries.borrow_mut();
    let entry = entries.get_mut(&id).ok_or(Error::Invalid)?;
    if !entry.entered
        || entry.waiting.is_some()
        || !matches!(entry.invocation.work, ProviderWork::Slot { .. })
        || entry.context.rd != Some(rd)
    {
        return Err(Error::Denied);
    }
    if entry.retirement == Some(rd) {
        return Ok(());
    }
    ctx.retire(rd)?;
    entry.retirement = Some(rd);
    Ok(())
}

fn reserve_token(link: &Link, id: u64, token: Token) -> Result<(), Error> {
    let entries = link.entries.borrow();
    let entry = entries.get(&id).ok_or(Error::Invalid)?;
    if !entry.entered
        || entry.waiting.is_some()
        || control(&entry.invocation.work)
    {
        return Err(Error::Invalid);
    }
    let mut reserved = link.reservations.borrow_mut();
    if reserved.contains_key(&token)
        || entries.values().any(|e| e.waiting == Some(token))
    {
        return Err(Error::Invalid);
    }
    if reserved.len() >= super::MAX_RECORDS
        || reserved.values().any(|r| r.invocation == id)
    {
        return Err(Error::NoSpace);
    }
    reserved.insert(token, Reservation { invocation: id, early: None });
    Ok(())
}

fn worker_done(
    kernel: &Kernel,
    link: &Link,
    token: Token,
    outcome: Outcome,
) -> Result<(), Error> {
    let bound = link
        .entries
        .borrow()
        .iter()
        .find(|(_, e)| e.waiting == Some(token))
        .map(|(id, _)| *id);
    if let Some(bound) = bound {
        worker_finished(kernel, link, bound, Ok(Reply::Ready(outcome)));
        return Ok(());
    }
    let mut reserved = link.reservations.borrow_mut();
    let reservation = reserved.get_mut(&token).ok_or(Error::Invalid)?;
    if reservation.early.is_some() {
        return Err(Error::Invalid);
    }
    reservation.early = Some(outcome);
    Ok(())
}

fn bind_pending(
    link: &Link,
    id: u64,
    token: Token,
) -> Result<Option<Outcome>, Error> {
    let mut entries = link.entries.borrow_mut();
    if entries.iter().any(|(other, e)| *other != id && e.waiting == Some(token))
    {
        return Err(Error::Invalid);
    }
    let mut reserved = link.reservations.borrow_mut();
    if reserved.get(&token).is_some_and(|r| r.invocation != id) {
        return Err(Error::Invalid);
    }
    let entry = entries.get_mut(&id).ok_or(Error::Invalid)?;
    entry.waiting = Some(token);
    Ok(reserved.remove(&token).and_then(|r| r.early))
}

fn hint_pending(link: &Link, id: u64) -> bool {
    link.entries.borrow().get(&id).is_some_and(|entry| {
        matches!(
            entry.invocation.work,
            ProviderWork::Slot { op: Op::Watch { .. } | Op::Close { .. }, .. }
        )
    })
}

pub(super) fn worker_finished(
    kernel: &Kernel,
    link: &Link,
    id: u64,
    result: Result<Reply<Out>, ServiceFault>,
) {
    let retirement = link
        .entries
        .borrow_mut()
        .get_mut(&id)
        .and_then(|entry| entry.retirement.take());
    if let (Some(module), Some(rd)) = (link.module.get(), retirement) {
        kernel.retire_returned(module, rd);
    }
    release_dependency(link, id);
    let credit = link
        .entries
        .borrow()
        .get(&id)
        .map(|e| (e.caller, e.invocation.chain, e.invocation.depth));
    if let Some((Some(caller), chain, 1)) = credit
        && link.active.borrow().get(&caller) == Some(&chain)
    {
        link.active.borrow_mut().remove(&caller);
    }
    if let Ok(Reply::Pending(token)) = result {
        if hint_pending(link, id) {
            worker_finished(kernel, link, id, Ok(Reply::ok(Out::Unit)));
            return;
        }
        match bind_pending(link, id, token) {
            Ok(Some(outcome)) => {
                worker_finished(kernel, link, id, Ok(Reply::Ready(outcome)));
            }
            Ok(None) => {}
            Err(error) => {
                worker_finished(kernel, link, id, Ok(Reply::err(error)));
            }
        }
        return;
    }
    let Some(entry) = link.entries.borrow_mut().remove(&id) else { return };
    link.reservations.borrow_mut().retain(|_, r| r.invocation != id);
    let Some(module) = link.module.get() else { return };
    let outcome = match result {
        Ok(Reply::Ready(outcome)) => outcome,
        Err(fault) => {
            link.status.set(Status::Lost);
            let _ = fault;
            mark_lost(kernel, &entry);
            Err(Error::Closed)
        }
        Ok(Reply::Pending(_)) => unreachable!(),
    };
    match &entry.invocation.work {
        ProviderWork::Start(_) => match outcome {
            Ok(Out::Unit) => link.status.set(Status::Ready),
            other => failed_start(
                kernel,
                link,
                module,
                other.err().unwrap_or(Error::Invalid),
            ),
        },
        ProviderWork::Stop => link.status.set(Status::Stopped),
        ProviderWork::Slot { .. } => {
            worker_outcome(kernel, link, module, entry, outcome);
        }
    }
}

fn mark_lost(kernel: &Kernel, entry: &Entry) {
    let mut s = kernel.state.borrow_mut();
    for caller in
        [entry.caller, entry.context.root_caller].into_iter().flatten()
    {
        if s.callers.contains_key(&caller) {
            s.lost.insert(caller);
        }
    }
}

fn failed_start(kernel: &Kernel, link: &Link, module: ModuleId, error: Error) {
    let index = module.0 as usize;
    let caller = kernel.state.borrow().modules[index].caller;
    kernel.caller_end(caller);
    let mut s = kernel.state.borrow_mut();
    s.modules[index].load_error = Some(error);
    s.modules[index].load_lost = link.status.get() == Status::Lost;
    s.modules[index].module = None;
    s.remove_module(index);
    drop(s);
    link.status.set(Status::Stopping);
    if matches!(link.submit(ProviderWork::Stop), Reply::Ready(Err(_))) {
        link.status.set(Status::Stopped);
    }
}

fn worker_outcome(
    kernel: &Kernel,
    link: &Link,
    module: ModuleId,
    entry: Entry,
    outcome: Outcome,
) {
    let id = entry.invocation.id;
    let ProviderWork::Slot { driver, op } = &entry.invocation.work else {
        return;
    };
    if matches!(op, Op::Read { .. }) && outcome.is_ok() {
        let mut s = kernel.state.borrow_mut();
        let now = s.now();
        if let Some(rd) =
            entry.context.rd.and_then(|rd| s.table.get_mut(rd).ok())
        {
            rd.atime = now;
        }
    }
    if matches!(op, Op::Open { .. }) {
        let s = kernel.state.borrow();
        let live = s
            .pending
            .cookie_of(module, id)
            .and_then(|h| s.handles.get(&h))
            .is_some_and(|slot| s.table.exists(slot.rd));
        drop(s);
        if outcome.is_err() || !matches!(outcome, Ok(Out::Handle(_))) {
            link.handles.set(link.handles.get().saturating_sub(1));
        }
        if !live && let Ok(Out::Handle(cookie)) = &outcome {
            // Reuse the Open's record and reserved Close cell, with its
            // original handle scope, even after caller_end removed metadata.
            let cookie = *cookie;
            let driver = *driver;
            let _ = kernel.calls(module).done(Token(id), Err(Error::Gone));
            let mut closing = entry;
            closing.invocation.work =
                ProviderWork::Slot { driver, op: Op::Close { h: cookie } };
            closing.waiting = None;
            closing.submitted = false;
            closing.entered = false;
            closing.waits_on.clear();
            link.entries.borrow_mut().insert(id, closing);
            return;
        }
    }
    if let Op::Close { h } = op {
        cancel_returned(kernel, link, *h, entry.context.handle);
        link.handles.set(link.handles.get().saturating_sub(1));
    }
    let _ = kernel.calls(module).done(Token(id), outcome);
}

fn cancel_returned(
    kernel: &Kernel,
    link: &Link,
    cookie: reovim_kernel_interface::Handle,
    handle: Option<reovim_kernel_interface::Handle>,
) {
    let waiting: Vec<_> = link
        .entries
        .borrow()
        .iter()
        .filter_map(|(id, e)| {
            (e.waiting.is_some()
                && e.context.handle == handle
                && matches!(e.invocation.work, ProviderWork::Slot {
                op: Op::Read { h, .. } | Op::Write { h, .. }
                    | Op::Call { h, .. }, ..
            } if h == cookie))
            .then_some(*id)
        })
        .collect();
    for id in waiting {
        worker_finished(kernel, link, id, Ok(Reply::err(Error::Cancelled)));
    }
}
