//! Trusted native owned-work binding; see `include/reovim-work.h`.
//!
//! The loader supplies this capability directly, outside the wire and the
//! seven Kernel calls. The C header owns transfer and lifetime rules.
//!
//! ```
//! use reovim_kernel_abi::work::{JOBS_ABI, RvOwnedWork};
//! assert_eq!(JOBS_ABI, 1);
//! let _empty = RvOwnedWork::NONE;
//! ```
use core::ffi::c_void;

use crate::RvReply;

/// Version of the trusted native jobs table.
pub const JOBS_ABI: u32 = 1;

/// One private work capsule, transferred as the C contract specifies.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RvOwnedWork {
    /// Owned Module data, never a borrowed execution context.
    pub data: *mut c_void,
    /// Admitted owned-input bytes; the producer bounds its result.
    pub bytes: u64,
    /// Execute once; no Kernel or Client calls.
    pub run: Option<unsafe extern "C" fn(*mut c_void) -> RvReply>,
    /// Signal cancellation without waiting, including while run executes.
    pub cancel: Option<unsafe extern "C" fn(*mut c_void)>,
    /// Destroy once after execution and all cancellation calls end.
    pub drop: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl RvOwnedWork {
    /// No transferred descriptor; useful before a nonblocking poll.
    pub const NONE: Self = Self {
        data: core::ptr::null_mut(),
        bytes: 0,
        run: None,
        cancel: None,
        drop: None,
    };
}

/// Trusted composition capability, copied by the native binder.
#[repr(C)]
pub struct RvJobs {
    /// Must equal [`JOBS_ABI`].
    pub abi: u32,
    /// Binding identity; never an `rv_calls` context.
    pub ctx: *mut c_void,
    /// Admit owned work, returning its job identity.
    pub start: Option<
        unsafe extern "C" fn(*mut c_void, *const RvOwnedWork) -> RvReply,
    >,
    /// Try a completion, transferring the descriptor only when finished.
    pub poll: Option<
        unsafe extern "C" fn(*mut c_void, u64, *mut RvOwnedWork) -> RvReply,
    >,
    /// Signal cancellation while retaining observation.
    pub cancel: Option<unsafe extern "C" fn(*mut c_void, u64) -> RvReply>,
    /// Discard observation without waiting; the executor destroys the data.
    pub release: Option<unsafe extern "C" fn(*mut c_void, u64) -> RvReply>,
}

/// Optional trusted `rv_module_bind_jobs` entry; it copies the table.
pub type BindJobs = unsafe extern "C" fn(*const RvJobs) -> RvReply;
