//! Owned provider execution across an executor boundary.
//!
//! Metadata remains with Runtime. Executors never receive a Kernel, borrowed
//! Calls or a Client context. A registration's factory constructs local
//! objects on their owner; parallel slots require explicit Send + Sync.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::task::Waker;

use crate::{
    Calls, Decl, Driver, DriverId, Error, Flags, Kind, Module, Op, Out,
    Outcome, Rd, Reply, Token,
};

/// Live handles per registration; reserve three control cells per handle.
pub const MAX_EXECUTION_HANDLES: usize = 64;
/// Independent roots; for example one held root leaves one normal slot.
pub const MAX_EXECUTION_ROOTS: usize = 2;
/// Reserved descendants; for example callbacks do not consume another root.
pub const MAX_EXECUTION_DESCENDANTS: usize = 16;
/// Paired watch-on/off and close; cleanup retains these under root pressure.
pub const MAX_EXECUTION_CONTROLS: usize = MAX_EXECUTION_HANDLES * 3;
/// Owned records, including two lifecycle cells; size endpoint queues here.
pub const MAX_EXECUTION_RECORDS: usize = MAX_EXECUTION_ROOTS
    + MAX_EXECUTION_DESCENDANTS
    + MAX_EXECUTION_CONTROLS
    + 2;

/// Execution stopped after entry; effects may already have happened.
///
/// This is a service failure, not a retryable Driver error. For example,
/// `Err(ServiceFault::ExecutionLost)` must never reexecute a claimed request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceFault {
    /// A worker exited without an outcome; retain the sequence receipt.
    ExecutionLost,
}

/// A Module/Driver set that explicitly permits concurrent slot entry.
///
/// Lifecycle runs on its executor owner. For example, a factory may share
/// an `Arc` containing a provider-private Mutex through both fields.
pub struct SharedBooted {
    /// Started and stopped on the lifecycle owner.
    pub module: Arc<dyn Module + Send + Sync>,
    /// `DriverId` order; slots may run concurrently.
    pub drivers: Vec<Arc<dyn Driver + Send + Sync>>,
}

/// One owned entry into a provider, using the existing operation forms.
///
/// For example, a read slot uses `Slot { driver: DriverId(0), op:
/// Op::Read { h: cookie, at: 0, len: 8 } }`; `h` is the provider cookie.
/// Watch uses `h.0` as its Resource descriptor, matching `Driver::watch`'s
/// existing rd argument; these forms never contain caller-owned handles.
#[derive(Clone, Debug)]
pub enum ProviderWork {
    /// Start after construction on the owner.
    Start(Rd),
    /// One of the seven Driver slots; handles contain provider cookies.
    Slot {
        /// Local Driver index.
        driver: DriverId,
        /// Existing Op vocabulary; only the seven Driver forms are valid.
        op: Op,
    },
    /// Stop on the owner after all admitted slots and cleanup finish.
    Stop,
}

/// Runtime-issued execution identity and owned input.
///
/// An executor returns the same `id` in every event. `chain` and `depth`
/// come from Runtime, not from a wire peer. Resuming preserves both; a
/// nested `Calls::submit` increments depth in Runtime, not in the executor.
#[derive(Clone, Debug)]
pub struct Invocation {
    /// Unique within the registration, including lifecycle entries.
    pub id: u64,
    /// Authenticated in-process root identity.
    pub chain: u64,
    /// Current call depth, retained across executor hops.
    pub depth: u8,
    /// Owned lifecycle or Driver entry.
    pub work: ProviderWork,
}

/// An owned request on a scoped Calls port.
///
/// `Submit(Op::Info { rd })` reuses the caller operation, while declaration
/// changes use their existing typed Calls arguments. No application wire
/// operation or borrowed data crosses this boundary.
pub enum CallsRequest {
    /// `Calls::register`.
    Register(DriverId, Rd, Option<String>),
    /// `Calls::name`.
    Name(Rd, Option<String>),
    /// `Calls::report`.
    Report(Rd, Flags, Vec<Decl>),
    /// `Calls::unregister`.
    Unregister(Rd),
    /// `Calls::changed`.
    Changed(Rd, Kind),
    /// `Calls::retire`; use the served Resource's admission-reserved cell.
    Retire(Rd),
    /// `Calls::reserve`; one unpublished token owned by this invocation.
    Reserve(Token),
    /// `Calls::done`; the invocation retains its scope through completion.
    Done(Token, Outcome),
    /// `Calls::submit`; open is its ordinary `Op::Open` convenience.
    Submit(Op),
}

/// One reserved response cell, consumed once outside metadata bookkeeping.
///
/// Implementations publish without waiting. For example, a hosted port has
/// a channel with one preallocated response slot and a single receiver.
pub trait CallsReply: Send {
    /// Publish the scoped call's response; never wait for its receiver.
    fn complete(self: Box<Self>, reply: Reply<Out>);
}

/// One executor event, with owned arguments and reserved response capacity.
///
/// Runtime authenticates `invocation` against its admitted records before
/// running a call or installing a completion. Unknown IDs grant no authority.
pub enum ExecutionEvent {
    /// Revalidate immediately before entry; only Unit authorizes the slot.
    Entering {
        /// Admitted invocation; no provider code has entered yet.
        invocation: u64,
        /// Queue admission stamp in the Kernel clock's nanosecond domain.
        queued_at: u64,
        /// Reserved reply cell; Cancelled refuses before the vtable.
        reply: Box<dyn CallsReply>,
    },
    /// A worker requests a short metadata or nested resource operation.
    Call {
        /// The admitted invocation supplying authority and chain lineage.
        invocation: u64,
        /// Queue admission stamp in the Kernel clock's nanosecond domain.
        queued_at: u64,
        /// Owned Calls arguments.
        request: CallsRequest,
        /// Reserved nonblocking response cell.
        reply: Box<dyn CallsReply>,
    },
    /// A vtable entry returned, or its worker was lost after entry.
    Finished {
        /// The admitted invocation whose lease may now be released.
        invocation: u64,
        /// Queue admission stamp in the Kernel clock's nanosecond domain.
        queued_at: u64,
        /// Owned reply; a provider Pending retains its declared meaning.
        result: Result<Reply<Out>, ServiceFault>,
    },
}

/// The executor's explicit slot affinity.
///
/// An `Owner` retains local Rc objects; `Parallel` requires `SharedBooted`'s
/// explicit Send + Sync Driver endpoints. Native ABI1 defaults to Owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Affinity {
    /// One owner serves all slots, including nested same-chain callbacks.
    Owner,
    /// Slots may enter concurrently; lifecycle stays on its owner.
    Parallel,
}

/// Thread-safe owned endpoint bound by hosted composition.
///
/// All methods are nonblocking. Refusal happens before entry; completion
/// and Calls events have capacity reserved by successful admission. Runtime
/// polls a bounded number between other owner turns, never draining to idle.
pub trait ExecutionOps: Send + Sync {
    /// Bind the endpoint's single scheduling owner before waiting.
    ///
    /// The Waker must be nonblocking and latched/coalesced: publication
    /// before a wait is never lost. Notify on events, continuation and
    /// transient contention retries. Rebinding must name the same task.
    fn set_waker(&self, waker: Waker);

    /// Registration affinity, used by Runtime's owner wait-cycle check.
    fn affinity(&self) -> Affinity;

    /// Admit one owned entry, or refuse before any provider effect.
    /// True means admitted. False means transient gate contention: Runtime
    /// retains its owned input and retries admission without running it.
    ///
    /// # Errors
    /// Busy/NoSpace on bounded admission exhaustion; Closed after retirement.
    fn try_submit(&self, invocation: Invocation) -> Result<bool, Error>;

    /// Take one ready event without waiting, or None while workers run.
    fn try_next(&self) -> Option<ExecutionEvent>;
}

/// Invoke one of the seven slots with existing Op/Out cookie semantics.
///
/// Used by executor adapters; for example `ProviderWork::Slot` passes its
/// owned `op` here with a fresh scoped Calls implementation. Invalid forms
/// are rejected before a vtable entry; replies own all returned bytes.
#[must_use]
pub fn invoke(driver: &dyn Driver, ctx: &dyn Calls, op: Op) -> Reply<Out> {
    match op {
        Op::Lookup { rd, name } => {
            mapped(driver.lookup(ctx, rd, &name), Out::Rd)
        }
        Op::Open { rd, rights } => {
            mapped(driver.open(ctx, rd, rights), |cookie| {
                Out::Handle(crate::Handle(cookie))
            })
        }
        Op::Read { h, at, len } => {
            mapped(driver.read(ctx, h.0, at, len as usize), Out::Bytes)
        }
        Op::Write { h, at, bytes } => {
            mapped(driver.write(ctx, h.0, at, &bytes), |n| {
                Out::Len(u32::try_from(n).unwrap_or(u32::MAX))
            })
        }
        Op::Call { h, api, method, input } => {
            mapped(driver.call(ctx, h.0, api, method, &input), Out::Bytes)
        }
        Op::Watch { h, on } => {
            mapped(driver.watch(ctx, Rd(h.0), on), |()| Out::Unit)
        }
        Op::Close { h } => mapped(driver.close(ctx, h.0), |()| Out::Unit),
        _ => Reply::err(Error::Invalid),
    }
}

fn mapped<T>(reply: Reply<T>, out: impl FnOnce(T) -> Out) -> Reply<Out> {
    match reply {
        Reply::Ready(answer) => Reply::Ready(answer.map(out)),
        Reply::Pending(token) => Reply::Pending(token),
    }
}
