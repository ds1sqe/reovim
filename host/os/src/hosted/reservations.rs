//! A save owns its path until installation or cleanup ends.

use super::{Error, ErrorKind, Path, io};
use std::sync::{Condvar, Mutex, PoisonError};

const MAX_REPLACEMENTS: usize = 64;
pub(super) const MAX_REPLACEMENT_BYTES: usize = 64 << 20;

static REPLACING: Mutex<
    alloc::collections::BTreeMap<std::path::PathBuf, usize>,
> = Mutex::new(alloc::collections::BTreeMap::new());

pub(super) struct Reservation(pub(super) std::path::PathBuf);

pub(super) fn reserved(path: &str, bytes: usize) -> Result<Reservation, Error> {
    let path = std::fs::canonicalize(path).or_else(|_| {
        let path = Path::new(path);
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Ok::<_, io::Error>(
            std::fs::canonicalize(parent)?.join(
                path.file_name()
                    .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?,
            ),
        )
    })?;
    let mut paths = REPLACING.lock().map_err(|_| Error::Io)?;
    let held: usize = paths.values().sum();
    if paths.len() >= MAX_REPLACEMENTS
        || bytes > MAX_REPLACEMENT_BYTES.saturating_sub(held)
        || paths.contains_key(&path)
    {
        return Err(Error::Io);
    }
    paths.insert(path.clone(), bytes);
    drop(paths);
    Ok(Reservation(path))
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut paths =
            REPLACING.lock().unwrap_or_else(PoisonError::into_inner);
        paths.remove(&self.0);
        if paths.is_empty() {
            IDLE.notify_all();
        }
    }
}

static IDLE: Condvar = Condvar::new();

pub fn finish_saves() {
    let paths = REPLACING.lock().unwrap_or_else(PoisonError::into_inner);
    drop(
        IDLE.wait_while(paths, |active| !active.is_empty())
            .unwrap_or_else(PoisonError::into_inner),
    );
}
