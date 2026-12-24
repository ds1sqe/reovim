//! Lets a test act while a save waits before or after its last look.

use alloc::vec::Vec;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

struct Held {
    path: PathBuf,
    looked: bool,
    reached: Sender<()>,
    released: Receiver<()>,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// The next save of one file waits, its copy synced, until this drops.
///
/// ```
/// # let dir = std::env::temp_dir();
/// # let path = dir.join(format!("reovim-hold-{}", std::process::id()));
/// # let path = path.to_str().unwrap();
/// use reovim_host::fs;
/// let held = fs::hold_save(path);
/// let mut save = fs::start_replace(
///     path, b"new".to_vec(), fs::Expected::Any, None,
/// )?;
/// while !held.reached() {}
/// assert_eq!((save.poll(), fs::stat(path).is_err()), (None, true));
/// drop(held);
/// while save.poll().is_none() {}
/// assert_eq!(fs::read_all(path)?, b"new");
/// # fs::remove(path)?;
/// # Ok::<(), reovim_host::Error>(())
/// ```
pub struct HeldSave {
    reached: Receiver<()>,
    _release: Sender<()>,
}

/// Hold the next save of `path`; see [`HeldSave`] for an example.
///
/// # Panics
/// If the directory of `path` is not there.
#[must_use]
pub fn hold_save(path: &str) -> HeldSave {
    hold(path, false)
}

/// Hold the next save of `path` that may be refused, after its last look
/// at the file and before it puts the copy there.
///
/// ```
/// # let dir = std::env::temp_dir();
/// # let path = dir.join(format!("reovim-swap-{}", std::process::id()));
/// # let path = path.to_str().unwrap();
/// use reovim_host::fs::{self, Expected, StageError};
/// let held = fs::hold_swap(path);
/// let mut save =
///     fs::start_replace(path, b"mine".to_vec(), Expected::Missing, None)?;
/// while !held.reached() {}
/// fs::write(path, 0, b"theirs")?;
/// drop(held);
/// while save.poll().is_none() {}
/// assert_eq!(save.poll_written(), Some(Err(StageError::Changed)));
/// assert_eq!(fs::read_all(path)?, b"theirs");
/// # fs::remove(path)?;
/// # Ok::<(), reovim_host::Error>(())
/// ```
///
/// # Panics
/// If the directory of `path` is not there.
#[must_use]
pub fn hold_swap(path: &str) -> HeldSave {
    hold(path, true)
}

fn hold(path: &str, looked: bool) -> HeldSave {
    let (reached, news) = channel();
    let (release, released) = channel();
    let path = real(path).unwrap();
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.push(Held { path, looked, reached, released });
    drop(held);
    HeldSave { reached: news, _release: release }
}

impl HeldSave {
    /// Whether the save waits now; true once. See [`HeldSave`].
    #[must_use]
    pub fn reached(&self) -> bool {
        self.reached.try_recv().is_ok()
    }
}

// The file itself may be gone or not there yet.
fn real(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let dir = path.parent()?.canonicalize().ok()?;
    Some(dir.join(path.file_name()?))
}

pub fn pause(path: &str, looked: bool) {
    let path = real(path);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let at = held.iter().position(|one| {
        one.looked == looked && Some(&one.path) == path.as_ref()
    });
    let one = at.map(|at| held.swap_remove(at));
    drop(held);
    if let Some(one) = one {
        let _ = one.reached.send(());
        // Dropping the other end is the release.
        let _ = one.released.recv();
    }
}
