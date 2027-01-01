//! A sibling stays in its creation directory even if a parent link moves.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use rustix::fs::{
    AtFlags, Mode, OFlags, fstat, openat, renameat, statat, unlinkat,
};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

#[path = "swap.rs"]
mod swap;
#[cfg(test)]
pub(super) use swap::PLAIN;

static NEXT: AtomicU64 = AtomicU64::new(1);
const NAME_BYTES: usize = 255;
const MAX_PENDING: usize = 64;

pub(super) struct Temporary {
    pub(super) file: File,
    pub(super) directory: File,
    name: String,
    /// Another program wrote into what has the name of the copy now, while
    /// that was the file. It stays, as those bytes are nowhere else.
    kept: AtomicBool,
}

pub(super) fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn create_sibling(
    directory: &File,
    base: &str,
    mode: Mode,
    next: &AtomicU64,
) -> io::Result<(File, String)> {
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::CLOEXEC;
    // The OS can reuse the process number of a stopped editor.
    loop {
        let id = next.fetch_add(1, Ordering::Relaxed);
        let suffix = format!(".{}.{id}~", std::process::id());
        let end = base.floor_char_boundary(NAME_BYTES - suffix.len());
        let name = format!("{}{suffix}", &base[..end]);
        if name == base {
            continue;
        }
        match openat(directory, &name, flags, mode) {
            Ok(fd) => return Ok((fd.into(), name)),
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

impl Temporary {
    pub(super) fn create(path: &str, private: bool) -> io::Result<Self> {
        let path = Path::new(path);
        let base = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let directory = File::open(directory(path))?;
        let mode = Mode::from_raw_mode(if private { 0o600 } else { 0o666 });
        let (file, name) = create_sibling(&directory, base, mode, &NEXT)?;
        Ok(Self { file, directory, name, kept: AtomicBool::new(false) })
    }

    pub(super) fn path(&self, path: &str) -> String {
        Path::new(path).with_file_name(&self.name).display().to_string()
    }

    // This tests the name now. A rename onto it between this check and
    // unlinkat, linkat or renameat can still remove or install another file.
    fn still_ours(&self) -> io::Result<bool> {
        let stored = fstat(&self.file)?;
        if stored.st_nlink == 0 {
            return Ok(false);
        }
        let current =
            statat(&self.directory, &self.name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok((current.st_dev, current.st_ino) == (stored.st_dev, stored.st_ino))
    }

    fn gone(&self) -> bool {
        match self.still_ours() {
            Ok(same) => !same,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }

    pub(super) fn remove(&self) -> io::Result<()> {
        recheck();
        self.unlink()
    }

    fn unlink(&self) -> io::Result<()> {
        if self.still_ours()? {
            unlinkat(&self.directory, &self.name, AtFlags::empty())?;
        }
        Ok(())
    }

    /// The last part of `path`, if the copy still stands beside it.
    fn beside<'a>(&self, path: &'a str) -> io::Result<&'a OsStr> {
        let path = Path::new(path);
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let here = directory(path).metadata()?;
        let old = self.directory.metadata()?;
        if (old.dev(), old.ino()) != (here.dev(), here.ino())
            || !self.still_ours()?
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(name)
    }

    pub(super) fn install(
        &self,
        path: &str,
        exclusive: bool,
    ) -> io::Result<()> {
        let name = self.beside(path)?;
        if exclusive {
            return self.put_new(name);
        }
        let dir = &self.directory;
        Ok(renameat(dir, &self.name, dir, name)?)
    }

    fn remains(&self) -> bool {
        self.unlink().is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
    }

    pub(super) fn discard(self, destination: &Path) {
        recheck();
        if !self.kept.load(Ordering::Relaxed) && self.remains() {
            let partial =
                Partial { destination: destination.into(), temp: self };
            // Drop displaced handles outside the lock.
            let displaced = pending().keep(partial);
            drop(displaced);
        }
    }
}

struct Partial {
    destination: PathBuf,
    temp: Temporary,
}

struct Pending {
    copies: Vec<Arc<Partial>>,
    dropped: Vec<String>,
}

impl Pending {
    const fn new() -> Self {
        Self { copies: Vec::new(), dropped: Vec::new() }
    }

    fn keep(&mut self, partial: Partial) -> Option<Arc<Partial>> {
        self.copies.push(Arc::new(partial));
        if self.copies.len() <= MAX_PENDING {
            return None;
        }
        // A writer owns a second reference until its removal finishes.
        // The incoming entry is always available if all others are busy.
        let idle = self
            .copies
            .iter()
            .position(|copy| Arc::strong_count(copy) == 1)
            .unwrap_or(MAX_PENDING);
        let old = self.copies.remove(idle);
        if self.dropped.len() == MAX_PENDING {
            self.dropped.remove(0);
        }
        self.dropped.push(old.temp.name.clone());
        Some(old)
    }

    fn for_write(&self, destination: &Path) -> Vec<Arc<Partial>> {
        self.copies
            .iter()
            .filter(|copy| copy.destination == destination)
            .cloned()
            .collect()
    }
}

fn pending() -> std::sync::MutexGuard<'static, Pending> {
    static PENDING: Mutex<Pending> = Mutex::new(Pending::new());
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn pending_for(destination: &Path) -> bool {
    pending().copies.iter().any(|copy| copy.destination == destination)
}

fn forget(copy: &Arc<Partial>) {
    pending().copies.retain(|item| !Arc::ptr_eq(item, copy));
}

// While idle the Server can retain a removed file until the next save
// or exit. Check one entry at a time without pinning the others or
// holding the table lock across filesystem calls.
pub(super) fn recheck() {
    let entries: Vec<_> = pending().copies.iter().map(Arc::downgrade).collect();
    for entry in entries {
        if let Some(copy) = entry.upgrade()
            && copy.temp.gone()
        {
            forget(&copy);
        }
    }
}

// A single writer owns this destination. No other name waits on its I/O.
pub(super) fn cleanup(destination: &Path) -> Option<String> {
    recheck();
    let copies = pending().for_write(destination);
    let mut left = None;
    for copy in copies {
        if copy.temp.remains() {
            left.get_or_insert_with(|| copy.temp.name.clone());
        } else {
            forget(&copy);
        }
    }
    left
}

pub fn take_dropped_partials() -> Vec<String> {
    core::mem::take(&mut pending().dropped)
}

#[cfg(test)]
#[path = "temporary_tests.rs"]
mod tests;
