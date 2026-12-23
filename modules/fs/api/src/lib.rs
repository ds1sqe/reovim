#![no_std]
#![forbid(unsafe_code)]
//! Filesystem operations declared independently of their native provider.

extern crate alloc;

pub mod climb;
mod inspected;

/// Composition's FS-owned directory identity lookup; it performs no I/O.
///
/// This injected service is not a Resource capability or a pathname grant.
/// Process grants validate its native cwd asynchronously before spawning.
///
/// ```
/// let unavailable: reovim_fs_api::Directory = alloc::rc::Rc::new(|_| {
///     Err(reovim_kernel_interface::Error::Unsupported)
/// });
/// # extern crate alloc;
/// ```
pub type Directory = alloc::rc::Rc<
    dyn Fn(
        reovim_kernel_interface::Rd,
    ) -> Result<alloc::vec::Vec<u8>, reovim_kernel_interface::Error>,
>;

use reovim_sdk::declare;

declare! {
    /// Every directory: a new empty file or a new directory below it.
    /// A name already on disk is `Stale`, one the mirror does not
    /// accept is `Invalid`.
    api fs ver 1 {
        0 create(name: utf8(255)) -> Rd: WRITE;
        1 mkdir(name: utf8(255)) -> Rd: WRITE;
    }
}

declare! {
    #[allow(unused_imports)]
    /// Every directory: the one the system finds at its `..`. A link's is
    /// above the directory it leads to, not above the link. Invalid when
    /// that is outside the root, Gone when no directory is here any more.
    ///
    /// ```
    /// use reovim_fs_api::above;
    /// assert_eq!(above::decl().method(0).unwrap().name, "above");
    /// ```
    api above ver 1 {
        0 above() -> Rd: READ;
    }
}

declare! {
    pub use crate::inspected::Entry;
    #[allow(unused_imports)]
    /// Observe the current entry behind a registered path, following links.
    /// Gone means the path is absent. Two present files with equal device
    /// and number refer to the same file, even under different names.
    /// Regular files and directories carry an identity. Special entries
    /// such as devices and FIFOs have their own result.
    ///
    /// ```
    /// use reovim_fs_api::entry;
    /// assert_eq!(entry::decl().method(0).unwrap().name, "inspect");
    /// ```
    api entry ver 2 {
        0 inspect() -> Entry: READ;
    }
    record Identity { device: u64, number: u64 }
}

declare! {
    pub use crate::entry::Identity;
    #[allow(unused_imports)]
    /// A successful filesystem save job remembers the identity of the file
    /// it installed, even if another writer has since replaced that path.
    /// The identity is Busy until the job has a successful result.
    ///
    /// ```
    /// use reovim_fs_api::installed;
    /// assert_eq!(installed::decl().method(0).unwrap().name, "identity");
    /// ```
    api installed ver 1 {
        0 identity() -> Identity: READ;
    }
}

declare! {
    /// Relative eligible file paths, without a Resource per entry.
    /// Empty `from` begins a sorted depth-first walk. Return `next`
    /// unchanged until empty; a page may have no paths and still continue.
    /// Tokens carry a path, directory boundary and cumulative counters;
    /// they remain valid after cache eviction, with no server cursor.
    /// Missing anchors are Stale; malformed tokens are Invalid. The
    /// supplied root must be the directory on which this method is called.
    ///
    /// The Fs owner applies nested `.gitignore` and `.ignore` files between
    /// its native root and the scanned paths. Deeper files and later rules
    /// win within each class; `.ignore` outranks `.gitignore`.
    /// An explicit root is admitted; inherited exclusions prune descendants.
    /// Patterns are case-sensitive Git byte globs with slash anchoring,
    /// directory-only
    /// rules, negation, escapes, `*`, `**`, `?` and bracket classes.
    /// Excluded directories are pruned; a descendant alone cannot restore
    /// one. Other hidden paths are included; `.git` metadata is omitted.
    /// Only regular files are eligible; non-file/non-directory entries such
    /// as FIFOs and sockets are omitted by the host metadata classification.
    /// Only regular ignore files are read, not symlinks. Git configuration,
    /// global excludes, `info/exclude`, `.rgignore` and index/tracked state
    /// are not consulted. There are no subprocess calls.
    ///
    /// Overflow refuses NoSpace: 65,536 inspected entries including root
    /// and reached ignored entries, 16,384 eligible files, 16 MiB encoded
    /// candidates and 1,024 UTF-8 bytes per relative path. Pruned descendants
    /// do not consume entry/file counts. Each page inspects at most 256
    /// entries and returns at most 256 files (the wire bound is 2,048).
    /// Newly entered rule scopes admit at most 1 MiB input and 4,096 rules
    /// cumulatively. Matching has an 8,388,608 token-position work budget
    /// per page. Exhaustion returns a continuation before the unfinished
    /// entry; one entry exceeding a fresh page budget refuses NoSpace.
    ///
    /// Metadata-validated caches retain at most 65,536 directory names and
    /// 16 MiB name/key/vector data; ignore inputs retain at most 1 MiB and
    /// 4,096 rules/files. Pressure evicts unborrowed snapshots or refuses
    /// NoSpace. Rule files are revalidated by their own mtime and size.
    /// This is not an atomic filesystem snapshot: changes before the
    /// continuation may be missed; changed rules affect subsequent pages.
    /// Only selection uses ordinary Resource lookup. Capacity bounds alone
    /// do not establish an input-to-frame latency budget.
    api scan ver 1 {
        0 scan(args: Scan) -> Page: READ;
    }
    record Scan { root: Rd, from: utf8(4096) }
    record Page { paths: [utf8(1024); 2048], next: utf8(4096) }
}

declare! {
    /// The sole native-path entry, declared only on the filesystem root.
    /// Map an absolute UTF-8 native path into this filesystem grant.
    /// `..` is the directory the system finds there, as `above` has it. The
    /// root is the directory it is: a path that reaches it through another
    /// link is below it as well, and the names after it stay as they are.
    /// Denied outside, Gone when absent or with no directory before a `..`
    /// (the existing Fs mapping of host NotFound), Invalid for malformed
    /// paths. Native details remain with Fs; its root is not published.
    api fs_native ver 1 {
        0 lookup(path: utf8(4096)) -> Rd: READ;
    }
}

declare! {
    /// Direct directory members, independent of previously opened paths.
    /// Version observes directory metadata. First captures it before
    /// reading the names once. While more is true, continue on the same
    /// handle. Another first or closing the handle drops the remainder.
    /// Resolve a name with Lookup only when its Resource is needed.
    ///
    /// ```
    /// use reovim_fs_api::members;
    /// assert_eq!(members::decl().method(0).unwrap().name, "version");
    /// ```
    api members ver 1 {
        0 version() -> u64: READ;
        1 first() -> Page: READ;
        2 more() -> Page: READ;
    }
    record Item { name: utf8(255), directory: bool }
    record Page { version: u64, items: [Item; 256], more: bool }
}

declare! {
    #[allow(unused_imports)]
    /// Begin a staged new file below a directory. The returned store.staged
    /// job installs only after seal. An occupied name refuses with Stale.
    /// Closing a directory handle opened with LINK drops unopened jobs.
    /// Other callers may close the directory before opening the job.
    /// Reading the job gives `store::Status` v3.
    ///
    /// ```
    /// use reovim_fs_api::creation;
    /// assert_eq!(creation::decl().method(0).unwrap().name, "begin_new");
    /// ```
    api creation ver 2 {
        0 begin_new(file: File) -> Rd: WRITE;
    }
    record File { name: utf8(255), length: u64 }
}

declare! {
    #[allow(unused_imports)]
    /// Stage a named copy to a file. Closing a file handle opened with
    /// LINK drops unopened store.staged jobs. Seal allows installation
    /// at the resolved path. A shared file is updated in place. See
    /// [`crate::PART_WRITTEN`] and [`crate::NO_TEMPORARY`] for status
    /// causes. Use store.staging for a retained source.
    /// Reading the job gives `store::Status` v3.
    ///
    /// ```
    /// use reovim_fs_api::copy;
    /// assert_eq!(copy::decl().method(0).unwrap().name, "begin");
    /// ```
    api copy ver 2 {
        0 begin(length: u64) -> Rd: WRITE;
    }
}

/// Prefix of a store error carrying the retained whole copy's path.
///
/// ```
/// use reovim_fs_api::PART_WRITTEN;
/// assert_eq!("PartWritten:x.1~".strip_prefix(PART_WRITTEN), Some("x.1~"));
/// ```
pub const PART_WRITTEN: &str = "PartWritten:";

/// The host failed to write the file. Asking again is no remedy.
///
/// ```
/// use reovim_fs_api::WRITE_FAILED;
/// assert_eq!(WRITE_FAILED, "I/O error");
/// ```
pub const WRITE_FAILED: &str = "I/O error";

/// Prefix of a store error carrying the directory that refused staging.
///
/// ```
/// use reovim_fs_api::NO_TEMPORARY;
/// assert_eq!("NoTemporary:/d".strip_prefix(NO_TEMPORARY), Some("/d"));
/// ```
pub const NO_TEMPORARY: &str = "NoTemporary:";

/// Prefix carrying the recovery path, empty if there was no sibling.
/// See [`PART_WRITTEN`].
pub const MODE_CHANGED: &str = "ModeChanged:";

/// A pinned save could not preserve ownership. See [`PART_WRITTEN`].
pub const KEEP_OWNER: &str = "KeepOwner";

/// A pinned save could not preserve the group. See [`PART_WRITTEN`].
pub const KEEP_GROUP: &str = "KeepGroup";

/// A pinned save could not preserve permissions. See [`PART_WRITTEN`].
pub const KEEP_MODE: &str = "KeepMode";

/// Prefix carrying the path of a pinned file with other names.
/// See [`PART_WRITTEN`].
pub const OTHER_NAMES: &str = "OtherNames:";

/// A replacement could not remake its missing directory.
///
/// ```
/// use reovim_fs_api::{MKDIR_DENIED, MKDIR_FAILED, MKDIR_TAKEN};
/// assert_ne!(MKDIR_FAILED, MKDIR_DENIED);
/// assert_ne!(MKDIR_FAILED, MKDIR_TAKEN);
/// ```
pub const MKDIR_FAILED: &str = "MkdirFailed";

/// Permission refused for [`MKDIR_FAILED`].
///
/// ```
/// assert_eq!(reovim_fs_api::MKDIR_DENIED, "MkdirDenied");
/// ```
pub const MKDIR_DENIED: &str = "MkdirDenied";

/// The directory name became occupied. See [`MKDIR_FAILED`].
///
/// ```
/// assert_eq!(reovim_fs_api::MKDIR_TAKEN, "MkdirTaken");
/// ```
pub const MKDIR_TAKEN: &str = "MkdirTaken";
