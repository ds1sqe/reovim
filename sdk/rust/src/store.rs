//! Durable byte replacement, independent of a Buffer or filesystem path.
//!
//! A start returns a READ job cell. Reading it is the explicit owner-thread
//! completion pump: it never waits, and emits Modify when it first observes
//! completion. Keep one reader open until finished; closing releases the job
//! without cancelling or undoing a replacement already started.
//!
//! ```ignore
//! let job = store::Call(&mut ctx, source).start(bytes)?;
//! let h = ctx.open(job, Rights::READ)?;
//! let status: store::Status = decode(&ops::read(ctx, h, 0, 128)?)?;
//! ```

crate::declare! {
    /// A Resource that can durably replace its complete byte content.
    /// `start` uses the wire's u32 byte-length bound and refuses overlaps.
    api store ver 1 {
        0 start(bytes: [u8; u32::MAX]) -> Rd: WRITE;
    }
    record Status { done: bool, error: utf8(16) }
}

pub use store::{Api, Call, Status, decl, dispatch, hash};
