//! A pinned descriptor and metadata fences; no whole-file read or mapping.

use std::fs::{File, Metadata};
use std::os::unix::fs::{FileExt, MetadataExt};

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::Error;
use crate::fs::SourceError;

pub struct Source {
    file: File,
    path: String,
    seen: Metadata,
    detached: bool,
    stale: bool,
}

fn host(error: std::io::Error) -> SourceError {
    SourceError::Host(error.into())
}

fn identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn content(a: &Metadata, b: &Metadata) -> bool {
    identity(a, b)
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
}

fn changed(a: &Metadata, b: &Metadata) -> bool {
    a.ctime() != b.ctime() || a.ctime_nsec() != b.ctime_nsec()
}

impl Source {
    pub fn open(path: &str) -> Result<Self, SourceError> {
        let file = File::open(path).map_err(host)?;
        let seen = file.metadata().map_err(host)?;
        if !seen.is_file() {
            return Err(SourceError::Host(Error::Unsupported));
        }
        Ok(Self {
            file,
            path: path.to_string(),
            seen,
            detached: false,
            stale: false,
        })
    }

    pub fn len(&self) -> u64 {
        self.seen.len()
    }

    fn moved(&self, now: &Metadata) -> Result<bool, SourceError> {
        if self.detached {
            return Ok(false);
        }
        match std::fs::metadata(&self.path) {
            Ok(meta) => Ok(!identity(&meta, now)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(true)
            }
            Err(error) => Err(host(error)),
        }
    }

    fn validate(&mut self) -> Result<(), SourceError> {
        if self.stale {
            return Err(SourceError::Stale);
        }
        let now = self.file.metadata().map_err(host)?;
        let moved = changed(&self.seen, &now) && self.moved(&now)?;
        // Rename/unlink changes ctime without changing the pinned bytes.
        self.stale =
            !content(&self.seen, &now) || changed(&self.seen, &now) && !moved;
        self.detached |= moved;
        if self.stale {
            return Err(SourceError::Stale);
        }
        self.seen = now;
        Ok(())
    }

    pub fn read(
        &mut self,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, SourceError> {
        if len > 65_536 {
            return Err(SourceError::Host(Error::Unsupported));
        }
        self.validate()?;
        let available = usize::try_from(self.len().saturating_sub(at))
            .unwrap_or(usize::MAX);
        let len = available.min(len);
        let mut bytes = alloc::vec![0; len];
        let read = if len == 0 {
            Ok(())
        } else {
            self.file.read_exact_at(&mut bytes, at).map_err(host)
        };
        self.validate()?;
        read?;
        Ok(bytes)
    }
}
