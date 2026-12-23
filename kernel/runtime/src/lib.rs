#![no_std]
#![forbid(unsafe_code)]
//! Kernel runtime: the Resource table, dispatch, Pending, watch and log.
//!
//! One metadata owner with local providers and owned executor endpoints.
//! Registered workers exchange bounded records, never a shared Kernel.
//! It enforces what
//! Documentation/Design/00-core.md and 01-core-runtime.md say and
//! nothing else.

extern crate alloc;

mod calls;
mod clients;
mod connection;
mod dispatch;
mod execution;
mod kernel;
mod log;
mod pending;
mod proxy;
mod retirement;
mod table;
mod watch;

pub use calls::ModuleCalls;
pub use connection::{Connection, Loader, NoLoader};
pub use kernel::{Heap, Kernel, Limits};
pub use table::{CORE, LIMITS, LOG, LOGLEVEL, MEM, Param, ROOT, SYS};
