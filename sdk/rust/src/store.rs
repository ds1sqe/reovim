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
//! let bytes = ops::read(ctx, h, 0, store::STATUS_BYTES)?;
//! let status: store::Status = decode(&bytes)?;
//! ```

/// A cause may include a retained copy path. See [`STATUS_BYTES`].
pub const ERROR_BYTES: u32 = 8192;

/// Maximum encoded status, including both the directory and the partial.
///
/// ```
/// use reovim_sdk::{encode, store};
/// let status = store::Status {
///     done: true, error: "Denied".into(),
///     directory: String::new(),
///     partial: String::new(),
/// };
/// assert!(encode(&status).len() <= store::STATUS_BYTES as usize);
/// ```
pub const STATUS_BYTES: u32 = 1 + 4 + ERROR_BYTES + 2 * (4 + 4096);

crate::declare! {
    use super::ERROR_BYTES;
    /// A Resource that can durably replace its complete byte content.
    /// `start` uses the wire's u32 byte-length bound and refuses overlaps.
    ///
    /// On success `directory` names the first directory made. On a
    /// directory refusal it names the failed component. Otherwise it is
    /// empty. Paths start at the mirror root, with a leading slash.
    /// On success `partial` names an earlier partial copy which cleanup
    /// could not remove. Otherwise it is empty.
    api store ver 3 {
        0 start(bytes: [u8; u32::MAX]) -> Rd: WRITE;
    }
    record Status {
        done: bool, error: utf8(ERROR_BYTES), directory: utf8(4096),
        partial: utf8(4096)
    }
}

pub use store::{Api, Call, Status, decl, dispatch, hash};

/// Completion cause when a directory occupied the replacement destination.
///
/// ```
/// use reovim_sdk::store;
/// let status = store::Status {
///     done: true, error: store::IS_DIRECTORY.into(),
///     directory: String::new(),
///     partial: String::new(),
/// };
/// assert_eq!(status.error, "IsDirectory");
/// ```
pub const IS_DIRECTORY: &str = "IsDirectory";

/// Completion cause when a pipe, a socket or a device is at the
/// destination. See [`IS_DIRECTORY`].
pub const NOT_FILE: &str = "NotFile";

/// Completion cause of a [`guarded`] job whose source changed.
///
/// ```
/// use reovim_sdk::store;
/// let status = store::Status {
///     done: true, error: store::CHANGED.into(),
///     directory: String::new(),
///     partial: String::new(),
/// };
/// assert_eq!(status.error, "SourceChanged");
/// ```
pub const CHANGED: &str = "SourceChanged";

crate::declare! {
    #[allow(unused_imports)]
    /// Bounded staging for a complete durable replacement.
    ///
    /// The returned job
    /// accepts ordered ordinary WRITE chunks of at most 65,536 bytes. Busy
    /// consumes no bytes; retry at the same offset. Keep one READ|WRITE
    /// handle until completion. No bytes install before seal. Unsupported
    /// refuses destinations requiring an in-place fallback.
    /// The returned job reports `store::Status` v3.
    api staging ver 2 {
        0 begin(length: u64) -> Rd: WRITE;
    }
}

crate::declare! {
    #[allow(unused_imports)]
    /// A staged replacement job.
    ///
    /// Seal requires the exact declared length;
    /// Busy leaves it unsealed. Closing before seal discards the stage;
    /// after seal the durable replacement continues without its observer.
    /// Ordinary READ returns `store::Status` v3 and pumps completion.
    api staged ver 2 {
        0 seal() -> (): WRITE;
    }
}

crate::declare! {
    #[allow(unused_imports)]
    /// A source version, opaque and comparable only on the same Resource.
    /// A replacement job reports the version it installed. A missing
    /// destination has no content to protect.
    ///
    /// ```
    /// use reovim_sdk::store::version;
    /// assert_eq!(version::decl().method(1).unwrap().name, "changed");
    /// ```
    api version ver 1 {
        0 capture() -> u64: READ;
        1 changed(expected: u64) -> bool: READ;
    }
}

crate::declare! {
    #[allow(unused_imports)]
    /// Check a guarded write against its captured source version. The
    /// source reports both facts from one observation. A missing file
    /// has neither content nor permissions to protect.
    ///
    /// ```
    /// use reovim_sdk::store::admission;
    /// assert_eq!(admission::decl().method(0).unwrap().name, "check");
    /// ```
    api admission ver 1 {
        0 check(expected: u64) -> State: READ;
    }
    record State { changed: bool, read_only: bool }
}

crate::declare! {
    #[allow(unused_imports)]
    /// Put bytes behind what a source has when they are written. What
    /// another program adds beside it stays, before them or behind. Says
    /// how many got in: fewer than all where the disk filled up.
    ///
    /// ```
    /// use reovim_sdk::store::appending;
    /// assert_eq!(appending::decl().method(0).unwrap().name, "append");
    /// ```
    api appending ver 1 {
        0 append(bytes: [u8; u32::MAX]) -> u32: WRITE;
    }
}

crate::declare! {
    #[allow(unused_imports)]
    /// Replace a source only while it holds a captured [`version`].
    ///
    /// `start` and `begin` return the jobs of [`Api::start`] and
    /// [`staging`]. The job looks at the source after its copy is durable
    /// and right before it installs it. A source changed by then ends the
    /// job with [`CHANGED`] and keeps its bytes. A missing one is written.
    ///
    /// ```
    /// use reovim_sdk::store::guarded;
    /// assert_eq!(guarded::decl().method(1).unwrap().name, "begin");
    /// ```
    api guarded ver 1 {
        0 start(request: Replace) -> Rd: WRITE;
        1 begin(request: Stage) -> Rd: WRITE;
    }
    record Replace { expected: u64, bytes: [u8; u32::MAX] }
    record Stage { expected: u64, length: u64 }
}
