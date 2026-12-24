//! Bounded producer input to the existing durable replacement owner.

use super::temporary::Temporary;
use super::{
    Error, File, Kind, Metadata, OpenOptions, ReplaceStep, Replacement, Stat,
    Vec, io, stamp,
};
use crate::fs::{Expected, StageError};
use crate::wake::Sender;
use alloc::string::ToString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};

const CHUNK: usize = 65_536;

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

impl Drop for Staged {
    fn drop(&mut self) {
        // Closing a sealed stream still leaves an install in progress.
        if !self.sealed {
            super::REPLACING.abandon(&self.writer.path);
        }
    }
}

impl Staged {
    pub fn partial(&self) -> Option<&str> {
        self.writer.partial()
    }

    pub fn poll(&mut self) -> Option<Result<super::Stat, StageError>> {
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

pub fn start_staged(
    path: &str,
    length: u64,
    over: Expected,
    wake: Option<Sender>,
) -> Result<Staged, Error> {
    start(path, length, (Install::Atomic, over), wake)
}

pub fn start_new(
    path: &str,
    length: u64,
    wake: Option<Sender>,
) -> Result<Staged, Error> {
    start(path, length, (Install::New, Expected::Any), wake)
}

pub fn start_copy(
    path: &str,
    length: u64,
    wake: Option<Sender>,
) -> Result<Staged, Error> {
    start(path, length, (Install::Copy, Expected::Any), wake)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Install {
    Whole,
    Atomic,
    New,
    Copy,
}

fn start(
    path: &str,
    length: u64,
    how: (Install, Expected),
    wake: Option<Sender>,
) -> Result<Staged, Error> {
    let (sender, receiver) = mpsc::sync_channel(2);
    // The writer says when it has taken a part, so the owner's next
    // part waits on this and not on a timer; the end wakes it through
    // the job itself.
    let taken = wake.clone();
    let writer =
        super::background_replace(path, wake, move |name, destination| {
            let send =
                |file: &mut File| fill(file, length, &receiver, taken.as_ref());
            stage(name, destination, length, how, |_| Ok(()), send)
        })?;
    Ok(Staged { sender, at: 0, length, sealed: false, writer })
}

impl From<std::io::Error> for StageError {
    fn from(error: std::io::Error) -> Self {
        Error::from(error).into()
    }
}

fn replace_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::IsADirectory => Error::IsDirectory,
        _ => error.into(),
    }
}

fn target(
    path: &str,
    install: Install,
) -> Result<Option<Metadata>, StageError> {
    admitted(path, fs::symlink_metadata(path), install)
}

/// A file replaced during the look has no name left. That is a count of 0
/// and not a second name.
fn other_names(meta: &Metadata) -> bool {
    meta.nlink() > 1
}

fn admitted(
    path: &str,
    found: io::Result<Metadata>,
    install: Install,
) -> Result<Option<Metadata>, StageError> {
    match found {
        Ok(_) if install == Install::New => Err(Error::Exists.into()),
        Ok(meta)
            if meta.is_file()
                && (!other_names(&meta) || install != Install::Atomic) =>
        {
            Ok(Some(meta))
        }
        Ok(meta) if meta.is_dir() => Err(Error::IsDirectory.into()),
        Ok(meta) if meta.is_file() => Err(StageError::OtherNames(path.into())),
        Ok(_) => Err(Error::Unsupported.into()),
        Err(error)
            if install != Install::Copy
                && error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn create_stage(
    path: &str,
    install: Install,
    linked: bool,
) -> Result<Option<Temporary>, StageError> {
    let old =
        if install == Install::New { None } else { target(path, install)? };
    let shared = old.as_ref().is_some_and(other_names);
    match Temporary::create(path, install == Install::Copy || old.is_some()) {
        Ok(file) => Ok(Some(file)),
        Err(_) if install == Install::Atomic => Err(Error::Unsupported.into()),
        Err(_) if linked || shared => {
            let dir =
                Path::new(path).parent().unwrap_or_else(|| Path::new("."));
            Err(StageError::NoTemporary(dir.display().to_string()))
        }
        // Plain whole saves already hold the complete bytes in memory.
        Err(_) if install == Install::Whole => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn whole(
    name: &str,
    destination: &Path,
    bytes: &[u8],
    over: Expected,
    observe: impl FnMut(ReplaceStep) -> io::Result<()>,
) -> Result<Stat, StageError> {
    stage(
        name,
        destination,
        bytes.len() as u64,
        (Install::Whole, over),
        observe,
        |file| Ok(file.write_all(bytes)?),
    )
}

/// The file a save goes to, by the name it was given and by its own.
struct Goal<'a> {
    name: &'a str,
    path: &'a str,
    over: Expected,
}

impl Goal<'_> {
    /// The last look. Only putting the copy in place comes after it, so
    /// call it when nothing else is left to wait for.
    fn unchanged(&self) -> Result<(), StageError> {
        #[cfg(feature = "test-hold")]
        crate::fs::hold::pause(self.path, false);
        if self.over == Expected::Any {
            return Ok(());
        }
        // A link can lead to another file by now.
        if self.changed(self.name)? || self.changed(self.path)? {
            return Err(StageError::Changed);
        }
        Ok(())
    }

    fn changed(&self, path: &str) -> Result<bool, Error> {
        match super::stat(path) {
            Ok(now) => Ok(self.over.changed(&now)),
            Err(Error::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn stage(
    name: &str,
    destination: &Path,
    length: u64,
    (install, over): (Install, Expected),
    mut observe: impl FnMut(ReplaceStep) -> io::Result<()>,
    send: impl FnOnce(&mut File) -> Result<(), Error>,
) -> Result<Stat, StageError> {
    let linked = install != Install::New
        && fs::symlink_metadata(name).is_ok_and(|m| m.is_symlink());
    let resolved;
    let path = if linked || install == Install::Copy {
        resolved = fs::canonicalize(name)?;
        resolved.to_str().ok_or(Error::Unsupported)?
    } else {
        name
    };
    let goal = Goal { name, path, over };
    let Some(mut temporary) = create_stage(path, install, linked)? else {
        return write_in_place(&goal, None, &mut observe, |file| {
            send(file)?;
            Ok(length)
        });
    };
    let mut overwrite_started = false;
    let result = (|| {
        send(&mut temporary.file)?;
        if (linked || install == Install::Copy)
            && fs::canonicalize(name)? != Path::new(path)
        {
            return Err(Error::NotFound.into());
        }
        if linked && super::stat(path)?.read_only {
            return Err(Error::Denied.into());
        }
        if let Some(old) = target(path, install)?
            && !replaceable(&temporary.file, &old, install)?
        {
            return copy_link(
                &goal,
                &mut temporary,
                length,
                &mut overwrite_started,
                &mut observe,
            );
        }
        observe(ReplaceStep::Written)?;
        let exclusive = install == Install::New;
        install_temporary(&goal, &temporary, exclusive, &mut observe)
    })();
    // After the first overwrite the sibling may be the only whole copy.
    if result.is_err() && !overwrite_started {
        temporary.discard(destination);
    }
    result
}

// A write or ownership change can clear set-id bits. Apply mode last,
// then check what the filesystem actually allowed.
fn replaceable(
    file: &File,
    old: &Metadata,
    install: Install,
) -> Result<bool, StageError> {
    if other_names(old) {
        return Ok(false);
    }
    let fresh = file.metadata()?;
    let owner = (fresh.uid() != old.uid()).then_some(old.uid());
    let group = (fresh.gid() != old.gid()).then_some(old.gid());
    if owner.is_some() || group.is_some() {
        let _ = std::os::unix::fs::fchown(file, owner, group);
    }
    let current = file.metadata()?;
    verified(file, old, (current.uid(), current.gid()), install)
}

fn verified(
    file: &File,
    old: &Metadata,
    (owner, group): (u32, u32),
    install: Install,
) -> Result<bool, StageError> {
    let mismatch = if owner != old.uid() {
        StageError::Owner
    } else if group != old.gid() {
        StageError::Group
    } else if !restore_mode(file, old) {
        StageError::Mode
    } else {
        return Ok(true);
    };
    // Pinned readers must continue to see the original bytes.
    if install == Install::Atomic {
        return Err(mismatch);
    }
    Ok(false)
}

fn restore_mode(file: &File, old: &Metadata) -> bool {
    file.set_permissions(old.permissions()).is_ok()
        && file.metadata().is_ok_and(|m| m.mode() == old.mode())
}

/// A mode set during the sync: the copy took the one before it.
fn keep_mode(file: &File, path: &str) -> Result<(), StageError> {
    let Ok(now) = fs::symlink_metadata(path) else { return Ok(()) };
    if !now.is_file() || file.metadata()?.mode() == now.mode() {
        return Ok(());
    }
    if !restore_mode(file, &now) {
        return Err(StageError::Mode);
    }
    Ok(file.sync_all()?)
}

fn write_in_place(
    goal: &Goal,
    copy: Option<&str>,
    observe: &mut impl FnMut(ReplaceStep) -> io::Result<()>,
    write: impl FnOnce(&mut File) -> Result<u64, Error>,
) -> Result<Stat, StageError> {
    goal.unchanged()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(copy.is_none())
        .truncate(false)
        .open(goal.path)
        .map_err(replace_error)?;
    let old = file.metadata()?;
    let result = write(&mut file).and_then(|len| Ok(file.set_len(len)?));
    let mode = file.metadata().is_ok_and(|m| m.mode() == old.mode())
        || restore_mode(&file, &old);
    if !mode {
        return Err(StageError::ModeChanged(copy.map(ToString::to_string)));
    }
    let finish = (|| -> Result<Stat, Error> {
        result?;
        observe(ReplaceStep::Written)?;
        file.sync_all()?;
        observe(ReplaceStep::Synced)?;
        Ok(stamp(goal.path, &file.metadata()?, Kind::File))
    })();
    finish.map_err(|error| {
        copy.map_or_else(
            || error.into(),
            |path| StageError::PartWritten(path.into()),
        )
    })
}

fn sync_copy(
    file: &File,
    step: ReplaceStep,
    observe: &mut impl FnMut(ReplaceStep) -> io::Result<()>,
) -> io::Result<()> {
    file.sync_all()?;
    observe(step)
}

// The sibling must survive a stopped process before the first overwrite.
fn copy_link(
    goal: &Goal,
    temporary: &mut Temporary,
    length: u64,
    overwrite_started: &mut bool,
    observe: &mut impl FnMut(ReplaceStep) -> io::Result<()>,
) -> Result<Stat, StageError> {
    use std::io::Seek;
    temporary.file.rewind()?;
    sync_copy(&temporary.file, ReplaceStep::CopySynced, observe)?;
    sync_copy(&temporary.directory, ReplaceStep::DirectorySynced, observe)?;
    let copy = temporary.path(goal.path);
    let installed = write_in_place(goal, Some(&copy), observe, |out| {
        *overwrite_started = true;
        let copied = io::copy(&mut temporary.file, out)?;
        if copied != length {
            return Err(Error::Io);
        }
        Ok(copied)
    })?;
    temporary.remove()?;
    Ok(installed)
}

fn install_temporary(
    goal: &Goal,
    temporary: &Temporary,
    exclusive: bool,
    mut observe: impl FnMut(ReplaceStep) -> io::Result<()>,
) -> Result<Stat, StageError> {
    let copy = temporary.path(goal.path);
    let installed = stamp(&copy, &temporary.file.metadata()?, Kind::File);
    temporary.file.sync_all()?;
    observe(ReplaceStep::Synced)?;
    goal.unchanged()?;
    if !exclusive {
        keep_mode(&temporary.file, goal.path)?;
    }
    if exclusive || goal.over == Expected::Any {
        temporary.install(goal.path, exclusive).map_err(replace_error)?;
    } else {
        #[cfg(feature = "test-hold")]
        crate::fs::hold::pause(goal.path, true);
        temporary.install_over(goal.path, goal.over, &mut observe)?;
    }
    observe(ReplaceStep::Installed)?;
    temporary.directory.sync_all()?;
    Ok(installed)
}

fn fill(
    file: &mut File,
    length: u64,
    input: &Receiver<Part>,
    taken: Option<&Sender>,
) -> Result<(), Error> {
    let mut at = 0_u64;
    while let Ok(part) = input.recv() {
        // A slot is free again: the owner's next part need not wait
        // for a timer. A closed receiver is its own end of the job.
        if let Some(taken) = taken {
            let _ = taken.notify();
        }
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
