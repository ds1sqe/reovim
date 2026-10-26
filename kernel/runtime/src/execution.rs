//! The metadata gate is an owner turn, not a shared Kernel lock. Records
//! own their input and reserved replies; each bounded turn releases every
//! State borrow before a provider entry. Legacy local providers still run
//! between turns on that owner; only registered executors isolate blocking
//! slots. No worker, socket or job is waited on by this gate.

use crate::Kernel;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::task::Waker;
use reovim_kernel_interface::execution::{ExecutionOps, ServiceFault};
use reovim_kernel_interface::{
    Caller, Driver, DriverId, Error, Handle, ModuleId, Rd, Reply,
};

mod events;
mod provider;
use events::{ready_parked, resume_parked, worker_event, worker_finished};
use provider::{Link, ProviderDriver, ProviderModule, Status};

const MAX_PROVIDERS: usize = 64;
use reovim_kernel_interface::execution::{
    MAX_EXECUTION_HANDLES as MAX_HANDLES, MAX_EXECUTION_RECORDS as MAX_RECORDS,
};

#[derive(Clone, Copy, Default)]
pub struct Context {
    pub chain: u64,
    pub depth: u8,
    pub caller: Option<Caller>,
    pub root_caller: Option<Caller>,
    pub handle: Option<Handle>,
    pub rd: Option<Rd>,
    pub retirement: Option<(ModuleId, Rd)>,
}

pub struct Workers {
    pub context: Rc<Cell<Context>>,
    pub next_chain: Cell<u64>,
    links: RefCell<Vec<Rc<Link>>>,
    active: Rc<RefCell<BTreeMap<Caller, u64>>>,
    cursor: Cell<usize>,
    waits: Rc<RefCell<BTreeMap<u64, Vec<u64>>>>,
    waker: RefCell<Option<Waker>>,
}

impl Workers {
    pub fn new() -> Self {
        Self {
            context: Rc::new(Cell::new(Context::default())),
            next_chain: Cell::new(1),
            links: RefCell::new(Vec::new()),
            active: Rc::new(RefCell::new(BTreeMap::new())),
            cursor: Cell::new(0),
            waits: Rc::new(RefCell::new(BTreeMap::new())),
            waker: RefCell::new(None),
        }
    }
    fn notify(&self) {
        let waker = self.waker.borrow().clone();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl Kernel {
    /// Admit a provider whose factory and lifecycle run on its executor.
    ///
    /// Unlike load, this returns admission, not successful start. Poll with
    /// [`Self::provider_ready`] while servicing [`Self::poll_workers`].
    /// Slots refuse Busy until start succeeds. For example, hosted composition
    /// passes `reovim_host::provider::owner(factory)` with its Driver count.
    /// # Errors
    /// `NoSpace` past 64 live/retiring providers or 256 Drivers; normal load
    /// name validation errors and executor refusal before start admission.
    pub fn load_provider(
        &self,
        name: &str,
        drivers: usize,
        endpoint: Arc<dyn ExecutionOps>,
    ) -> Result<ModuleId, Error> {
        if self.worker_retiring(name) {
            return Err(Error::Busy);
        }
        if self.workers.links.borrow().len() >= MAX_PROVIDERS || drivers > 256 {
            return Err(Error::NoSpace);
        }
        if let Some(waker) = self.workers.waker.borrow().as_ref() {
            endpoint.set_waker(waker.clone());
        }
        let link = Rc::new(Link {
            name: name.into(),
            affinity: endpoint.affinity(),
            waits: self.workers.waits.clone(),
            active: self.workers.active.clone(),
            endpoint,
            context: self.workers.context.clone(),
            module: Cell::new(None),
            status: Cell::new(Status::Starting),
            next: Cell::new(1),
            entries: RefCell::new(BTreeMap::new()),
            handles: Cell::new(0),
            reservations: RefCell::new(BTreeMap::new()),
        });
        let drivers = u32::try_from(drivers).map_err(|_| Error::NoSpace)?;
        let slots: Vec<Rc<dyn Driver>> = (0..drivers)
            .map(|id| {
                Rc::new(ProviderDriver { link: link.clone(), id: DriverId(id) })
                    as Rc<dyn Driver>
            })
            .collect();
        let module = Rc::new(ProviderModule(link.clone()));
        let id = self.load(name, module, slots)?;
        link.module.set(Some(id));
        self.workers.links.borrow_mut().push(link);
        Ok(id)
    }

    /// Observe asynchronous provider start after bounded worker polling.
    ///
    /// `Ok(false)` means still starting; `Ok(true)` means slots are enabled.
    /// # Errors
    /// Invalid for an unknown registration; its start error after refusal;
    /// Closed after worker loss or retirement. See [`Self::load_provider`].
    pub fn provider_ready(&self, module: ModuleId) -> Result<bool, Error> {
        if let Some(error) = self
            .state
            .borrow()
            .modules
            .get(module.0 as usize)
            .and_then(|row| row.load_error)
        {
            return Err(error);
        }
        let links = self.workers.links.borrow();
        let link = links
            .iter()
            .find(|l| l.module.get() == Some(module))
            .ok_or(Error::Invalid)?;
        match link.status.get() {
            Status::Starting => Ok(false),
            Status::Ready => Ok(true),
            _ => Err(Error::Closed),
        }
    }

    /// Execution loss during construction/start, retained after retirement.
    ///
    /// A load returning Closed may have entered code; this distinguishes it
    /// from a provider's known start refusal. Never automatically retry lost
    /// construction. See [`Self::provider_ready`] and [`Self::load_provider`].
    #[must_use]
    pub fn provider_service_fault(
        &self,
        module: ModuleId,
    ) -> Option<ServiceFault> {
        self.state
            .borrow()
            .modules
            .get(module.0 as usize)
            .filter(|row| row.load_lost)
            .map(|_| ServiceFault::ExecutionLost)
    }

    /// Bind one nonblocking, latched owner wake for existing and later workers.
    ///
    /// For example, a hosted scheduler forwards this to its bounded inbound
    /// channel. Bind before blocking for input; event publication before that
    /// wait remains observable. One Kernel has one scheduling owner.
    /// # Errors
    /// Busy if a different scheduling task is already bound.
    pub fn set_worker_waker(&self, waker: &Waker) -> Result<(), Error> {
        let mut bound = self.workers.waker.borrow_mut();
        if let Some(existing) = bound.as_ref() {
            return existing.will_wake(waker).then_some(()).ok_or(Error::Busy);
        }
        *bound = Some(waker.clone());
        drop(bound);
        let links = self.workers.links.borrow().clone();
        for link in links {
            link.endpoint.set_waker(waker.clone());
        }
        Ok(())
    }

    /// Whether provider execution or deferred cleanup still needs pumping.
    ///
    /// Returned Pending alone is dormant. Bind [`Self::set_worker_waker`]
    /// before blocking; its event wake also permits waiting during a slot.
    #[must_use]
    pub fn workers_active(&self) -> bool {
        self.workers.links.borrow().iter().any(|link| {
            link.entries.borrow().values().any(|entry| entry.waiting.is_none())
        })
    }

    /// Service at most `budget` ready records/admissions, never wait.
    ///
    /// Call this between owner turns, for example `kernel.poll_workers(16)`
    /// before checking terminal input. No slot runs inside a metadata borrow.
    pub fn poll_workers(&self, budget: usize) -> usize {
        let links = self.workers.links.borrow().clone();
        let mut handled = 0;
        while handled < budget && service_one(self, &links) {
            handled += 1;
        }
        self.workers
            .links
            .borrow_mut()
            .retain(|l| l.status.get() != Status::Stopped);
        if handled == budget
            && budget != 0
            && links.iter().any(|link| {
                link.controls_ready() || ready_parked(self, link).is_some()
            })
        {
            self.workers.notify();
        }
        handled
    }

    /// A worker lost after entry: the outcome is unknown, never retry it.
    ///
    /// A wire carrier closes instead of encoding this as a Driver refusal.
    /// See [`Self::load_provider`] and the `ExecutionLost` fault schedule.
    #[must_use]
    pub fn service_fault(&self, caller: Caller) -> Option<ServiceFault> {
        self.state
            .borrow()
            .lost
            .contains(&caller)
            .then_some(ServiceFault::ExecutionLost)
    }

    pub(crate) fn worker_open_handle(
        &self,
        module: ModuleId,
        id: u64,
        handle: Handle,
    ) {
        let links = self.workers.links.borrow();
        let Some(link) = links.iter().find(|l| l.module.get() == Some(module))
        else {
            return;
        };
        if let Some(entry) = link.entries.borrow_mut().get_mut(&id) {
            entry.context.handle = Some(handle);
        }
    }

    pub(crate) fn is_worker(&self, module: ModuleId) -> bool {
        self.workers
            .links
            .borrow()
            .iter()
            .any(|l| l.module.get() == Some(module))
    }

    pub(crate) fn worker_retiring(&self, name: &str) -> bool {
        self.workers.links.borrow().iter().any(|link| {
            link.name == name && link.status.get() == Status::Stopping
        })
    }

    pub(crate) fn worker_busy(&self, module: ModuleId) -> bool {
        self.workers
            .links
            .borrow()
            .iter()
            .any(|l| l.module.get() == Some(module) && l.busy())
    }
}

fn service_one(kernel: &Kernel, links: &[Rc<Link>]) -> bool {
    for _ in 0..links.len() {
        let cursor = kernel.workers.cursor.get() % links.len();
        kernel.workers.cursor.set(cursor + 1);
        let link = &links[cursor];
        if publish_control(kernel, link) {
            return true;
        }
        if resume_parked(kernel, link) {
            return true;
        }
        if let Some(event) = link.endpoint.try_next() {
            worker_event(kernel, link, event);
            return true;
        }
    }
    false
}

fn publish_control(kernel: &Kernel, link: &Link) -> bool {
    let Some(progress) = link.publish_controls() else { return false };
    if let Err((id, error)) = progress {
        worker_finished(kernel, link, id, Ok(Reply::err(error)));
    }
    true
}
