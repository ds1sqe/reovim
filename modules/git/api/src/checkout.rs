//! Composition's owned checkout authority, independent of index staging.
//!
//! Preparation is cancellable. An accepted checkout remains owned until Git
//! exits, even after its observer closes; polling never performs native I/O.
//!
//! ```
//! use reovim_git_api::checkout::{Request, Transactions, Unsupported};
//! let request = Request {
//!     cwd: b"/worktree".to_vec(),
//!     reference: b"refs/heads/main".to_vec(),
//!     expected: alloc::vec![b'a'; 40],
//! };
//! assert!(Unsupported.begin(request).is_err());
//! # extern crate alloc;
//! ```

pub use crate::index::Failure;
use alloc::{boxed::Box, string::String, vec::Vec};

/// The exact discovered worktree, full listed reference and prepared tip.
pub struct Request {
    /// Absolute authorized worktree root, not the caller's subdirectory.
    pub cwd: Vec<u8>,
    /// Full local or remote-tracking reference, at most 1024 raw bytes.
    pub reference: Vec<u8>,
    /// Full lowercase hexadecimal commit identity, 40 or 64 bytes.
    pub expected: Vec<u8>,
}

/// Terminal native observation; no failure implies rollback after acceptance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Empty on success; otherwise a Git State.error spelling.
    pub error: String,
    /// Retained raw stderr, at most 4096 bytes.
    pub detail: Vec<u8>,
    /// Retained raw stdout, at most 65536 bytes.
    pub output: Vec<u8>,
    /// A retained stream is only a prefix; the child was still drained.
    pub truncated: bool,
    /// Sorted raw refusal paths, when native framing has one reconstruction.
    /// None means unavailable, including ambiguous native diagnostics.
    pub blocked: Option<Vec<Vec<u8>>>,
}

/// Bounded preparation, a cancellable handoff, then owned completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Preparation or accepted native execution is still running.
    Pending,
    /// Native identities have been prepared; dropping still cancels.
    Prepared,
    /// The child has exited and its bounded diagnostics are retained.
    Finished(Report),
}

/// Nonblocking observer over one owned checkout.
pub trait Transaction {
    /// Observe preparation/completion without waiting.
    fn poll(&mut self) -> Status;
    /// Accept the checkout cut; it subsequently survives observer close.
    ///
    /// # Errors
    /// A closed, failed or unprepared transaction refuses before mutation.
    fn commit(&mut self) -> Result<(), Failure>;
}

/// Separate worktree-write authority selected by composition.
pub trait Transactions {
    /// Admit bounded preparation; native work runs outside the owner.
    ///
    /// # Errors
    /// Malformed input, missing grants and admission pressure refuse.
    fn begin(&self, request: Request) -> Result<Box<dyn Transaction>, Failure>;
}

/// Empty composition: analysis remains usable without checkout authority.
pub struct Unsupported;

impl Transactions for Unsupported {
    fn begin(&self, _: Request) -> Result<Box<dyn Transaction>, Failure> {
        Err(Failure { name: "Unsupported".into(), detail: Vec::new() })
    }
}
