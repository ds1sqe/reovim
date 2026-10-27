//! A guarded lease over positional source bytes, independent of storage.
//!
//! ```ignore
//! let lease = source::Call(&mut ctx, file).lease()?;
//! let h = ctx.open(lease.over, Rights::READ)?;
//! let prefix = ops::read(ctx, h, 0, 16)?;
//! ops::close(ctx, h)?;
//! ```

crate::declare! {
    #[allow(clippy::module_inception, unused_imports)]
    /// Acquire a bounded READ lease with a captured byte length.
    ///
    /// Reads use ordinary positional Read, at most 65,536 bytes per call.
    /// EOF shortens a read; an offset past EOF returns empty bytes.
    /// A detected backing change is Stale, including zero-length reads.
    /// Path replacement preserves the leased identity. This is not an
    /// immutable snapshot against external in-place writers. Keep a READ
    /// handle open: the last reader closes and retires the lease Resource.
    api source ver 1 {
        0 lease() -> Lease: READ;
    }
    record Lease { over: Rd, length: u64 }
}

pub use source::{Api, Call, Lease, decl, dispatch, hash};
