//! Bounded producer input to the existing durable replacement owner.

use super::{Error, File, Metadata, OpenOptions, Replacement, Vec};
use alloc::format;
use alloc::string::ToString;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

const CHUNK: usize = 65_536;
const RESIDENT: usize = 4 * CHUNK;

enum Part {
    Bytes(Vec<u8>),
    Seal,
}

pub struct Staged {
    sender: SyncSender<Part>,
    at: u64,
    length: u64,
    sealed: bool,
    writer: Replacement,
}

impl Staged {
    pub fn poll(&mut self) -> Option<Result<super::Stat, Error>> {
        self.writer.poll()
    }

    pub fn write(&mut self, at: u64, bytes: &[u8]) -> Result<bool, Error> {
        let end = at.checked_add(bytes.len() as u64).ok_or(Error::Io)?;
        if self.sealed
            || at != self.at
            || end > self.length
            || bytes.len() > CHUNK
        {
            return Err(Error::Io);
        }
        if !self.send(Part::Bytes(bytes.to_vec()))? {
            return Ok(false);
        }
        self.at = end;
        Ok(true)
    }

    pub fn seal(&mut self) -> Result<bool, Error> {
        if self.sealed {
            return Ok(true);
        }
        if self.at != self.length {
            return Err(Error::Io);
        }
        if !self.send(Part::Seal)? {
            return Ok(false);
        }
        self.sealed = true;
        Ok(true)
    }

    fn send(&self, part: Part) -> Result<bool, Error> {
        match self.sender.try_send(part) {
            Ok(()) => Ok(true),
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Disconnected(_)) => Err(Error::Io),
        }
    }
}

pub fn start_staged(path: &str, length: u64) -> Result<Staged, Error> {
    start(path, length, Install::Atomic)
}

pub fn start_new(path: &str, length: u64) -> Result<Staged, Error> {
    start(path, length, Install::New)
}

pub fn start_copy(path: &str, length: u64) -> Result<Staged, Error> {
    start(path, length, Install::Copy)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Install {
    Atomic,
    New,
    Copy,
}

fn start(path: &str, length: u64, install: Install) -> Result<Staged, Error> {
    let owned = path.to_string();
    let (sender, receiver) = mpsc::sync_channel(2);
    let writer = super::background_replace(path, RESIDENT, move || {
        receive(&owned, length, &receiver, install, |_| Ok(()))
    })?;
    Ok(Staged { sender, at: 0, length, sealed: false, writer })
}

fn target(path: &str, install: Install) -> Result<Option<Metadata>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) if install == Install::New => Err(Error::Exists),
        Ok(meta) if meta.is_file() && meta.nlink() == 1 => Ok(Some(meta)),
        Ok(meta) if install == Install::Copy && linked(&meta) => {
            if !std::fs::metadata(path)?.is_file() {
                return Err(Error::Unsupported);
            }
            Ok(Some(meta))
        }
        Ok(meta) if meta.is_dir() => Err(Error::IsDirectory),
        Ok(_) => Err(Error::Unsupported),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn linked(meta: &Metadata) -> bool {
    meta.is_symlink() || (meta.is_file() && meta.nlink() > 1)
}

fn receive(
    path: &str,
    length: u64,
    input: &Receiver<Part>,
    install: Install,
    mut observe: impl FnMut(super::ReplaceStep) -> std::io::Result<()>,
) -> Result<super::Stat, Error> {
    if install != Install::New {
        target(path, install)?;
    }
    let temporary = format!("{path}.{}~", std::process::id());
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| match install {
            Install::Atomic => Error::Unsupported,
            _ => error.into(),
        })?;
    let result = fill(&mut file, length, input).and_then(|()| {
        let old = target(path, install)?;
        if old.as_ref().is_some_and(linked) {
            let stat = copy_link(path, &mut file, length, &mut observe)?;
            std::fs::remove_file(&temporary)?;
            return Ok(stat);
        }
        observe(super::ReplaceStep::Written)?;
        super::install_temporary(
            path,
            &temporary,
            &file,
            old,
            install == Install::New,
            &mut observe,
        )
        .map_err(super::replace_error)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

// Only a sealed named copy may update a shared inode.
fn copy_link(
    path: &str,
    file: &mut File,
    length: u64,
    observe: &mut impl FnMut(super::ReplaceStep) -> std::io::Result<()>,
) -> Result<super::Stat, Error> {
    use std::io::Seek;
    file.rewind()?;
    file.sync_all()?;
    super::write_in_place(path, false, observe, |out| {
        let copied = std::io::copy(file, out)?;
        if copied != length {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        Ok(copied)
    })
}

fn fill(
    file: &mut File,
    length: u64,
    input: &Receiver<Part>,
) -> Result<(), Error> {
    let mut at = 0_u64;
    while let Ok(part) = input.recv() {
        match part {
            Part::Bytes(bytes) => at = appended(file, at, length, &bytes)?,
            Part::Seal if at == length => return Ok(()),
            Part::Seal => return Err(Error::Io),
        }
    }
    Err(Error::Io)
}

fn appended(
    file: &mut File,
    at: u64,
    length: u64,
    bytes: &[u8],
) -> Result<u64, Error> {
    let end = at.checked_add(bytes.len() as u64).ok_or(Error::Io)?;
    if end > length || bytes.len() > CHUNK {
        return Err(Error::Io);
    }
    file.write_all(bytes)?;
    Ok(end)
}

#[cfg(test)]
#[path = "staged_tests.rs"]
mod tests;
