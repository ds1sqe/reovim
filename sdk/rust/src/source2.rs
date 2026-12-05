//! An issuer-owned lease over positional source bytes; see the API contract.
//!
//! Open a reader while the issuer is live. The reader can still read the
//! same bytes after the issuer closes.
//!
//! ```
//! use reovim_kernel_interface::{Calls, Rights};
//! use reovim_sdk::{ops, source2};
//! # use reovim_client::Host;
//! # use reovim_kernel_interface::Error;
//! # use reovim_sdk::{cell, walk::ROOT};
//! # let rig = reovim_rig::Rig::new("source2-doc");
//! # rig.file("note", b"hello");
//! # let host = Host::over(rig.client(), || 1);
//! # let own = host.own();
//! # let mut ctx: &dyn Calls = &own;
//! # let file = cell::resolve(ctx, ROOT, "/module/fs/root/note")?;
//! let issuer = ctx.open(file, Rights::READ)?;
//! let lease = source2::Call(&mut ctx, issuer).lease()?;
//! let reader = ctx.open(lease.over, Rights::READ)?;
//! ops::close(ctx, issuer)?;
//! assert_eq!(ops::read(ctx, reader, 0, 5)?, b"hello");
//! ops::close(ctx, reader)?;
//! # Ok::<(), Error>(())
//! ```

crate::declare! {
    #[allow(clippy::module_inception, unused_imports)]
    /// Acquire a bounded READ lease with a captured byte length.
    ///
    /// Keep the original issuer handle open until the first successful READ
    /// open of `over`, which transfers ownership to readers. Closing the
    /// issuer before transfer retires its unused lease; the last reader
    /// retires it after transfer. A Close reply proves handle removal, not
    /// necessarily completed provider cleanup.
    ///
    /// Reads use ordinary positional Read, at most 65,536 bytes per call.
    /// EOF shortens a read; an offset past EOF returns empty bytes.
    /// A detected backing change is Stale, including zero-length reads.
    /// Path replacement preserves the leased identity. This is not an
    /// immutable snapshot against external in-place writers.
    api source ver 2 {
        0 lease() -> Lease: READ;
    }
    record Lease { over: Rd, length: u64 }
}

pub use source::{Api, Call, Lease, decl, dispatch, hash};
