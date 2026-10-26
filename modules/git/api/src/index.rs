//! Composition's narrowly granted, nonblocking index transaction table.
//!
//! The hosted adapter owns Git-directory lookup, lockfiles and atomic
//! publication. The provider supplies captured identities and content; it
//! never names a lock or index filename. Native work runs off the owner.

use alloc::{boxed::Box, string::String, vec::Vec};

/// One captured stage-zero entry; absence represents an untracked path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Regular-file mode, 0o100644 or 0o100755.
    pub mode: u32,
    /// Full lowercase hexadecimal blob identity (40 or 64 bytes).
    pub oid: Vec<u8>,
}

/// Owned transaction input, bounded by the Git provider's admission.
pub struct Request {
    /// Authorized exact worktree directory; the adapter binds its gitdir.
    pub cwd: Vec<u8>,
    /// Repository-relative raw path, following File's path rules.
    pub path: Vec<u8>,
    /// Entry that must still match under the native index lock.
    pub expected: Option<Entry>,
    /// Complete index content after applying only the selected hunk.
    pub bytes: Vec<u8>,
}

/// A truthful failure before publication, or Indeterminate after its cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Git State.error spelling, at most 32 bytes.
    pub name: String,
    /// Bounded raw diagnostic, at most 4096 bytes; never silently truncated.
    pub detail: Vec<u8>,
}

/// Retained transaction status. Prepared holds the index lock and a fully
/// constructed candidate. The provider fences the Buffer before commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Native preparation/publication has not completed.
    Pending,
    /// Candidate is ready; dropping the transaction aborts it.
    Prepared,
    /// Atomic index publication completed.
    Committed,
    /// Terminal refusal; an ambiguous publication reports Indeterminate.
    Failed(Failure),
}

/// One transaction. Polling and commit never perform native I/O or wait.
/// Drop cancels before commit; an accepted commit survives observer close.
pub trait Transaction {
    /// Read retained status without waiting.
    fn poll(&mut self) -> Status;
    /// Accept the irreversible publication cut after the Buffer fence.
    ///
    /// # Errors
    /// Closed or failed preparations refuse without publishing.
    fn commit(&mut self) -> Result<(), Failure>;
}

/// Separate index-write authority supplied only by composition.
pub trait Transactions {
    /// Admit bounded preparation without waiting on native operations.
    ///
    /// # Errors
    /// Missing grants, malformed input and admission pressure refuse.
    fn begin(&self, request: Request) -> Result<Box<dyn Transaction>, Failure>;
}

/// Empty composition; reads remain usable without mutation authority.
pub struct Unsupported;

impl Transactions for Unsupported {
    fn begin(&self, _: Request) -> Result<Box<dyn Transaction>, Failure> {
        Err(Failure { name: "Unsupported".into(), detail: Vec::new() })
    }
}
