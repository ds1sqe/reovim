//! A save owns its path until installation or cleanup ends.

use super::{Arc, Error, ErrorKind, Path, Vec, io};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, PoisonError};

pub(super) const MAX_REPLACEMENTS: usize = 64;
pub(super) const MAX_REPLACEMENT_BYTES: usize = 64 << 20;

// Every worker, including one waiting for cleanup, counts against both
// limits. The order also covers another lost link while a copy waits.
pub(super) static REPLACING: Reservations = Reservations::new();

pub(super) struct Reservations {
    writers: Mutex<Vec<Writer>>,
    released: Condvar,
}

struct Writer {
    path: Arc<PathBuf>,
    bytes: usize,
    abandoned: bool,
    #[cfg(test)]
    on_wait: Option<super::mpsc::SyncSender<()>>,
}

pub(super) struct Reservation<'a> {
    table: &'a Reservations,
    pub(super) path: Arc<PathBuf>,
    waiting: bool,
}

fn destination(path: &str) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).or_else(|_| {
        let path = Path::new(path);
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Ok(std::fs::canonicalize(parent)?.join(
            path.file_name()
                .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?,
        ))
    })
}

impl Reservations {
    pub(super) const fn new() -> Self {
        Self { writers: Mutex::new(Vec::new()), released: Condvar::new() }
    }

    pub(super) fn reserved(
        &self,
        path: &str,
        bytes: usize,
    ) -> Result<Reservation<'_>, Error> {
        self.reserve(path, bytes, false)
    }

    pub(super) fn worker(
        &self,
        path: &str,
        bytes: usize,
    ) -> Result<Reservation<'_>, Error> {
        self.reserve(path, bytes, true)
    }

    fn reserve(
        &self,
        path: &str,
        bytes: usize,
        can_wait: bool,
    ) -> Result<Reservation<'_>, Error> {
        let path = destination(path)?;
        let mut writers = self.writers.lock().map_err(|_| Error::Io)?;
        let held: usize = writers.iter().map(|w| w.bytes).sum();
        if writers.len() >= MAX_REPLACEMENTS
            || bytes > MAX_REPLACEMENT_BYTES.saturating_sub(held)
        {
            return Err(Error::Io);
        }
        let mut matching =
            writers.iter().filter(|w| *w.path == path).peekable();
        let waiting = matching.peek().is_some();
        if matching.any(|w| !can_wait || !w.abandoned) {
            return Err(Error::Io);
        }
        let path = Arc::new(path);
        writers.push(Writer {
            path: path.clone(),
            bytes,
            abandoned: false,
            #[cfg(test)]
            on_wait: None,
        });
        drop(writers);
        Ok(Reservation { table: self, path, waiting })
    }

    // The producer may outlive a failed worker. Match this particular
    // reservation, never a later writer with the same path.
    pub(super) fn abandon(&self, path: &Arc<PathBuf>) {
        let mut writers =
            self.writers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(writer) =
            writers.iter_mut().find(|w| Arc::ptr_eq(&w.path, path))
        {
            writer.abandoned = true;
        }
    }
}

impl Reservation<'_> {
    fn blocked(&self, writers: &mut [Writer]) -> bool {
        let Some(owner) = writers.iter_mut().find(|w| w.path == self.path)
        else {
            return false;
        };
        let blocked = !Arc::ptr_eq(&owner.path, &self.path);
        #[cfg(test)]
        if blocked && let Some(notice) = owner.on_wait.take() {
            let _ = notice.try_send(());
        }
        blocked
    }

    pub(super) fn wait(&self, name: &str) -> Result<(), Error> {
        if !self.waiting {
            return Ok(());
        }
        // Cleanup for this name may have to wait indefinitely.
        super::temporary::recheck();
        let writers =
            self.table.writers.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.table
                .released
                .wait_while(writers, |writers| self.blocked(writers))
                .unwrap_or_else(PoisonError::into_inner),
        );
        // A link or parent may have moved while the old worker ran.
        if destination(name)? != *self.path {
            return Err(Error::NotFound);
        }
        Ok(())
    }
}

// Hold the old worker until another worker actually waits for its name.
#[cfg(test)]
pub(super) fn on_wait(path: &Arc<PathBuf>) -> super::mpsc::Receiver<()> {
    let (notice, waiting) = super::mpsc::sync_channel(1);
    let mut writers = REPLACING.writers.lock().unwrap();
    let own = writers.iter_mut().find(|w| Arc::ptr_eq(&w.path, path));
    own.unwrap().on_wait = Some(notice);
    drop(writers);
    waiting
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut writers =
            self.table.writers.lock().unwrap_or_else(PoisonError::into_inner);
        writers.retain(|w| !Arc::ptr_eq(&w.path, &self.path));
        if writers.is_empty() || writers.iter().any(|w| w.path == self.path) {
            self.table.released.notify_all();
        }
    }
}

pub fn finish_saves() {
    let writers =
        REPLACING.writers.lock().unwrap_or_else(PoisonError::into_inner);
    drop(
        REPLACING
            .released
            .wait_while(writers, |active| !active.is_empty())
            .unwrap_or_else(PoisonError::into_inner),
    );
}
