//! How long a test waits for the disk or another program. host/os, which
//! this crate stands on, takes this file by its path, as its tests may
//! not depend on what depends on it.

/// How long a wait on the disk or on another program may take, for a wake.
///
/// A shared disk can take many seconds over one sync, and a busy machine
/// as many over a few runs of Git, so this tells what never ends from
/// what is late. A limit that measures the editor itself is not this one.
/// `apps/reovim/disk-wait.sh` is the same limit for the scripts.
///
/// ```
/// use reovim_rig::{DISK_WAIT, DISK_WAIT_MS};
/// assert_eq!(DISK_WAIT.as_millis(), u128::from(DISK_WAIT_MS));
/// ```
pub const DISK_WAIT_MS: u64 = 60_000;

/// [`DISK_WAIT_MS`] as a [`std::time::Duration`].
pub const DISK_WAIT: std::time::Duration =
    std::time::Duration::from_millis(DISK_WAIT_MS);
