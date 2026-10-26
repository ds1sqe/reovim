//! Provider admission, local vtable facade and retained invocation leases.
use super::{Context, MAX_HANDLES, MAX_RECORDS};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use reovim_kernel_interface::execution::{
    Affinity, CallsReply, ExecutionOps, Invocation, ProviderWork,
};
use reovim_kernel_interface::{
    Caller, Calls, Driver, DriverId, Error, Handle, Hash, Module, ModuleId, Op,
    Out, Outcome, Rd, Reply, Rights, Token,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Status {
    Starting,
    Ready,
    Lost,
    Stopping,
    Stopped,
}

pub(super) struct Parked {
    pub(super) token: Token,
    pub(super) caller: Caller,
    pub(super) reply: Box<dyn CallsReply>,
}

pub(super) struct Entry {
    pub(super) invocation: Invocation,
    pub(super) caller: Option<Caller>,
    pub(super) waiting: Option<Token>,
    pub(super) submitted: bool,
    pub(super) waits_on: Vec<u64>,
    pub(super) entered: bool,
    pub(super) context: Context,
    pub(super) parked: Option<Parked>,
    pub(super) retirement: Option<Rd>,
}

pub(super) struct Reservation {
    pub(super) invocation: u64,
    pub(super) early: Option<Outcome>,
}

pub(super) struct Link {
    pub(super) name: String,
    pub(super) affinity: Affinity,
    pub(super) waits: Rc<RefCell<BTreeMap<u64, Vec<u64>>>>,
    pub(super) active: Rc<RefCell<BTreeMap<Caller, u64>>>,
    pub(super) endpoint: Arc<dyn ExecutionOps>,
    pub(super) context: Rc<Cell<Context>>,
    pub(super) module: Cell<Option<ModuleId>>,
    pub(super) status: Cell<Status>,
    pub(super) next: Cell<u64>,
    pub(super) entries: RefCell<BTreeMap<u64, Entry>>,
    pub(super) handles: Cell<usize>,
    pub(super) reservations: RefCell<BTreeMap<Token, Reservation>>,
}

impl Link {
    pub(super) fn submit(&self, work: ProviderWork) -> Reply<Out> {
        if let Err(error) = self.check(&work) {
            return Reply::err(error);
        }
        let opening =
            matches!(work, ProviderWork::Slot { op: Op::Open { .. }, .. });
        let stopping = matches!(work, ProviderWork::Stop);
        let id = if stopping { u64::MAX } else { self.next.get() };
        let Some(next) =
            (if stopping { Some(self.next.get()) } else { id.checked_add(1) })
        else {
            return Reply::err(Error::NoSpace);
        };
        let context = Context { retirement: None, ..self.context.get() };
        if matches!(
            work,
            ProviderWork::Slot { op: Op::Watch { on: true, .. }, .. }
        ) && self.entries.borrow().values().any(|entry| {
            entry.context.handle == context.handle
                && matches!(
                    entry.invocation.work,
                    ProviderWork::Slot { op: Op::Watch { .. }, .. }
                )
        }) {
            return Reply::err(Error::Busy);
        }
        let root = context.depth == 1
            && matches!(
                work,
                ProviderWork::Slot {
                    op: Op::Lookup { .. }
                        | Op::Open { .. }
                        | Op::Read { .. }
                        | Op::Write { .. }
                        | Op::Call { .. },
                    ..
                }
            );
        if root
            && context
                .caller
                .is_some_and(|c| self.active.borrow().contains_key(&c))
        {
            return Reply::err(Error::Busy);
        }
        let dependency = if context.depth > 1 && !cleanup(&work) {
            owner_dependencies(self, context.chain)
        } else {
            Ok(Vec::new())
        };
        let waits_on = match dependency {
            Ok(blocker) => blocker,
            Err(error) => return Reply::err(error),
        };
        let invocation =
            Invocation { id, chain: context.chain, depth: context.depth, work };
        let deferred = matches!(
            invocation.work,
            ProviderWork::Slot { op: Op::Close { .. } | Op::Watch { .. }, .. }
        );
        let submitted = if deferred {
            false
        } else {
            match self.endpoint.try_submit(invocation.clone()) {
                Ok(submitted) => submitted,
                Err(error) => return Reply::err(error),
            }
        };
        if root && let Some(caller) = context.caller {
            self.active.borrow_mut().insert(caller, context.chain);
        }
        if !waits_on.is_empty() {
            self.waits.borrow_mut().insert(context.chain, waits_on.clone());
        }
        self.next.set(next);
        self.handles.set(self.handles.get() + usize::from(opening));
        let entry = Entry {
            invocation,
            caller: context.caller,
            waiting: None,
            submitted,
            waits_on,
            entered: false,
            context,
            parked: None,
            retirement: None,
        };
        self.entries.borrow_mut().insert(id, entry);
        Reply::Pending(Token(id))
    }

    fn check(&self, work: &ProviderWork) -> Result<(), Error> {
        if matches!(*work, ProviderWork::Slot { .. })
            && self.status.get() != Status::Ready
            && !cleanup(work)
        {
            return Err(Error::Busy);
        }
        if !control(work)
            && self
                .entries
                .borrow()
                .values()
                .filter(|entry| !control(&entry.invocation.work))
                .count()
                >= reovim_kernel_interface::execution::MAX_EXECUTION_ROOTS
                + reovim_kernel_interface::execution::MAX_EXECUTION_DESCENDANTS
        {
            return Err(Error::Busy);
        }
        let opening =
            matches!(*work, ProviderWork::Slot { op: Op::Open { .. }, .. });
        if opening && self.handles.get() >= MAX_HANDLES {
            return Err(Error::NoSpace);
        }
        let closing =
            matches!(work, ProviderWork::Slot { op: Op::Close { .. }, .. });
        let entries = self.entries.borrow();
        let closing_records = entries
            .values()
            .filter(|e| {
                matches!(
                    e.invocation.work,
                    ProviderWork::Slot { op: Op::Close { .. }, .. }
                )
            })
            .count();
        // Each admitted Open owns a Close cell until cleanup acknowledges it.
        let used = entries.len() + self.handles.get() - closing_records;
        if !closing && used + 1 + usize::from(opening) > MAX_RECORDS {
            return Err(Error::Busy);
        }

        Ok(())
    }

    pub(super) fn slot(&self, driver: DriverId, op: Op) -> Reply<Out> {
        self.submit(ProviderWork::Slot { driver, op })
    }

    pub(super) fn controls_ready(&self) -> bool {
        let entries = self.entries.borrow();
        entries.values().any(|entry| eligible_close(&entries, entry))
    }

    pub(super) fn publish_controls(&self) -> Option<Result<(), (u64, Error)>> {
        let entries = self.entries.borrow();
        let next = entries
            .iter()
            .find(|(_, entry)| eligible_close(&entries, entry))
            .map(|(id, entry)| (*id, entry.invocation.clone()));
        drop(entries);
        let (id, invocation) = next?;
        let retiring = cleanup(&invocation.work);
        match self.endpoint.try_submit(invocation) {
            Ok(true) => {
                self.entries.borrow_mut().get_mut(&id)?.submitted = true;
                return Some(Ok(()));
            }
            Err(error) if !retiring => {
                return Some(Err((id, error)));
            }
            Ok(false) | Err(_) => {}
        }
        None
    }

    pub(super) fn busy(&self) -> bool {
        !self.entries.borrow().is_empty()
    }
}

pub(super) const fn cleanup(work: &ProviderWork) -> bool {
    matches!(
        work,
        ProviderWork::Stop
            | ProviderWork::Slot {
                op: Op::Close { .. } | Op::Watch { on: false, .. },
                ..
            }
    )
}

fn owner_dependencies(link: &Link, chain: u64) -> Result<Vec<u64>, Error> {
    if link.affinity == Affinity::Parallel || chain == 0 {
        return Ok(Vec::new());
    }
    let blockers: Vec<_> = link
        .entries
        .borrow()
        .values()
        .filter(|e| e.waiting.is_none() && !cleanup(&e.invocation.work))
        .map(|e| e.invocation.chain)
        .filter(|other| *other != chain)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let waits = link.waits.borrow();
    let mut remaining = blockers.clone();
    let mut seen = BTreeSet::new();
    while let Some(at) = remaining.pop() {
        if at == chain {
            return Err(Error::Busy);
        }
        if seen.insert(at) {
            remaining.extend(waits.get(&at).into_iter().flatten().copied());
        }
    }
    Ok(blockers)
}

pub(super) fn release_dependency(link: &Link, id: u64) {
    let entries = link.entries.borrow();
    let Some(entry) = entries.get(&id) else { return };
    let mut waits = link.waits.borrow_mut();
    if !entry.waits_on.is_empty()
        && waits.get(&entry.invocation.chain) == Some(&entry.waits_on)
    {
        waits.remove(&entry.invocation.chain);
    }
}

fn eligible_close(entries: &BTreeMap<u64, Entry>, entry: &Entry) -> bool {
    if entry.submitted {
        return false;
    }
    let work = &entry.invocation.work;
    if !control(work) {
        return true;
    }
    let earlier_watch = entries.values().any(|other| {
        other.invocation.id < entry.invocation.id
            && other.context.handle == entry.context.handle
            && matches!(
                other.invocation.work,
                ProviderWork::Slot { op: Op::Watch { .. }, .. }
            )
    });
    if earlier_watch {
        return false;
    }
    let ProviderWork::Slot { op: Op::Close { h }, .. } = work else {
        return true;
    };
    !entries.values().any(|other| {
        other.invocation.id != entry.invocation.id
            && other.waiting.is_none()
            && leased_cookie(&other.invocation.work) == Some(*h)
            && (other.submitted || other.invocation.id < entry.invocation.id)
    })
}

pub(super) const fn control(work: &ProviderWork) -> bool {
    matches!(
        work,
        ProviderWork::Start(_)
            | ProviderWork::Stop
            | ProviderWork::Slot {
                op: Op::Close { .. } | Op::Watch { .. },
                ..
            }
    )
}

const fn leased_cookie(work: &ProviderWork) -> Option<Handle> {
    match work {
        ProviderWork::Slot {
            op:
                Op::Read { h, .. }
                | Op::Write { h, .. }
                | Op::Call { h, .. }
                | Op::Close { h },
            ..
        } => Some(*h),
        _ => None,
    }
}

pub(super) struct ProviderModule(pub(super) Rc<Link>);

impl Module for ProviderModule {
    fn start(&self, _: &dyn Calls, home: Rd) -> Result<(), Error> {
        match self.0.submit(ProviderWork::Start(home)) {
            Reply::Pending(_) => Ok(()),
            Reply::Ready(Err(error)) => Err(error),
            Reply::Ready(Ok(_)) => Err(Error::Invalid),
        }
    }

    fn stop(&self) {
        self.0.status.set(Status::Stopping);
        if matches!(self.0.submit(ProviderWork::Stop), Reply::Ready(Err(_))) {
            self.0.status.set(Status::Stopped);
        }
    }
}

pub(super) struct ProviderDriver {
    pub(super) link: Rc<Link>,
    pub(super) id: DriverId,
}

fn mapped<T>(
    reply: Reply<Out>,
    extract: impl FnOnce(Out) -> Option<T>,
) -> Reply<T> {
    match reply {
        Reply::Pending(token) => Reply::Pending(token),
        Reply::Ready(Err(error)) => Reply::err(error),
        Reply::Ready(Ok(out)) => extract(out).ok_or(Error::Invalid).into(),
    }
}

impl Driver for ProviderDriver {
    fn lookup(&self, _: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        mapped(
            self.link.slot(self.id, Op::Lookup { rd, name: name.into() }),
            |out| resource(&out),
        )
    }

    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        mapped(self.link.slot(self.id, Op::Open { rd, rights }), |out| {
            cookie(&out)
        })
    }

    fn read(
        &self,
        _: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let Ok(len) = u32::try_from(len) else {
            return Reply::err(Error::Invalid);
        };
        mapped(
            self.link.slot(self.id, Op::Read { h: Handle(cookie), at, len }),
            bytes,
        )
    }

    fn write(
        &self,
        _: &dyn Calls,
        cookie: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        let op = Op::Write { h: Handle(cookie), at, bytes: buf.to_vec() };
        mapped(self.link.slot(self.id, op), |out| length(&out))
    }

    fn call(
        &self,
        _: &dyn Calls,
        cookie: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let op =
            Op::Call { h: Handle(cookie), api, method, input: input.to_vec() };
        mapped(self.link.slot(self.id, op), bytes)
    }

    fn watch(&self, _: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        let op = Op::Watch { h: Handle(rd.0), on };
        mapped(self.link.slot(self.id, op), |out| {
            (out == Out::Unit).then_some(())
        })
    }

    fn close(&self, _: &dyn Calls, cookie: u64) -> Reply<()> {
        mapped(
            self.link.slot(self.id, Op::Close { h: Handle(cookie) }),
            |out| (out == Out::Unit).then_some(()),
        )
    }
}

fn bytes(out: Out) -> Option<Vec<u8>> {
    if let Out::Bytes(bytes) = out { Some(bytes) } else { None }
}

const fn resource(out: &Out) -> Option<Rd> {
    if let Out::Rd(rd) = out { Some(*rd) } else { None }
}

const fn cookie(out: &Out) -> Option<u64> {
    if let Out::Handle(h) = out { Some(h.0) } else { None }
}

const fn length(out: &Out) -> Option<usize> {
    if let Out::Len(n) = out { Some(*n as usize) } else { None }
}
