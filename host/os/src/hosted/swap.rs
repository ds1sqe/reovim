//! Swaps two names, so that what another program put there is seen before
//! it goes. At every step the name holds one whole file.

use super::Temporary;
use crate::backend::ReplaceStep;
use crate::fs::{Expected, StageError};
use crate::{Kind, Stat};
use core::sync::atomic::Ordering;
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RenameFlags, fchmod, fstat, linkat,
    openat, renameat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::io;

type Observe<'a> = &'a mut dyn FnMut(ReplaceStep) -> io::Result<()>;

/// What a file is, and its size and time; and its mode.
fn seen(stat: &rustix::fs::Stat) -> (Stat, Mode) {
    let file = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile;
    let seconds = u64::try_from(stat.st_mtime).unwrap_or(0);
    let now = Stat {
        kind: if file { Kind::File } else { Kind::Dir },
        len: u64::try_from(stat.st_size).unwrap_or(0),
        mtime: seconds
            .saturating_mul(1_000_000_000)
            .saturating_add(stat.st_mtime_nsec),
        identity: (stat.st_dev, stat.st_ino),
        read_only: false,
        directory_mode: 0,
    };
    (now, Mode::from_raw_mode(stat.st_mode))
}

/// A kernel or a file system without these flags, or a sandbox that
/// refuses a call it does not know.
const fn unknown(error: Errno) -> bool {
    matches!(
        error,
        Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP | Errno::PERM
    )
}

/// Somebody made the file that had to be missing.
fn taken(error: io::Error) -> StageError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => StageError::Changed,
        _ => error.into(),
    }
}

impl Temporary {
    fn named(&self, name: &OsStr, flags: RenameFlags) -> Result<(), Errno> {
        #[cfg(test)]
        if PLAIN.get() {
            return Err(Errno::INVAL);
        }
        let dir = &self.directory;
        renameat_with(dir, &self.name, dir, name, flags)
    }

    /// What stands under the name of the copy now.
    fn held(&self) -> io::Result<(Stat, Mode)> {
        let flags = AtFlags::SYMLINK_NOFOLLOW;
        Ok(seen(&statat(&self.directory, &self.name, flags)?))
    }

    fn unlink_held(&self) -> io::Result<()> {
        Ok(unlinkat(&self.directory, &self.name, AtFlags::empty())?)
    }

    /// Put the copy under a free name. A competing creation wins intact.
    pub(super) fn put_new(&self, name: &OsStr) -> io::Result<()> {
        super::recheck();
        match self.named(name, RenameFlags::NOREPLACE) {
            Err(error) if unknown(error) => {
                let dir = &self.directory;
                linkat(dir, &self.name, dir, name, AtFlags::empty())?;
                self.unlink()
            }
            result => Ok(result?),
        }
    }

    /// Put the copy over the file a save was made for, or refuse. The two
    /// names are swapped, and only then the old file is looked at: nobody
    /// can put another one there in between.
    pub(in crate::backend) fn install_over(
        &self,
        path: &str,
        over: Expected,
        observe: Observe,
    ) -> Result<(), StageError> {
        let name = self.beside(path)?;
        let ours = seen(&fstat(&self.file).map_err(io::Error::from)?);
        observe(ReplaceStep::Looked)?;
        let swapped = match over {
            Expected::Missing => Err(Errno::NOENT),
            _ => self.named(name, RenameFlags::EXCHANGE),
        };
        match swapped {
            Ok(()) => {}
            // Removed since, or never there: it must still be free.
            Err(Errno::NOENT) => {
                return self.put_new(name).map_err(taken);
            }
            Err(error) if unknown(error) => {
                let dir = &self.directory;
                renameat(dir, &self.name, dir, name)
                    .map_err(io::Error::from)?;
                return Ok(());
            }
            Err(error) => return Err(io::Error::from(error).into()),
        }
        observe(ReplaceStep::Swapped)?;
        let refused = match self.held() {
            Ok((now, _)) if now.kind != Kind::File || over.changed(&now) => {
                StageError::Changed
            }
            Ok((_, old)) if self.take_mode(old, ours.1).is_err() => {
                StageError::Mode
            }
            Ok(_) => {
                // The save is done: a file that stays beside is no failure.
                let _ = self.unlink_held();
                return Ok(());
            }
            Err(error) => error.into(),
        };
        self.give_back(name, ours, observe)?;
        Err(refused)
    }

    /// The mode of the old file, where it was set after the copy was
    /// `given` one. A mode set on the copy itself since is newer.
    fn take_mode(&self, old: Mode, given: Mode) -> Result<(), Errno> {
        if old == given || seen(&fstat(&self.file)?).1 != given {
            return Ok(());
        }
        fchmod(&self.file, old)?;
        if seen(&fstat(&self.file)?).1 == old {
            return Ok(());
        }
        // Else a refusal would pass this one on to the file.
        fchmod(&self.file, given)?;
        Err(Errno::PERM)
    }

    /// Swap until what comes out is what was `put` there last. Anything
    /// else is newer than both, so it goes back.
    fn give_back(
        &self,
        name: &OsStr,
        put: (Stat, Mode),
        observe: Observe,
    ) -> io::Result<()> {
        observe(ReplaceStep::Returning)?;
        let inside = self.held()?;
        match self.named(name, RenameFlags::EXCHANGE) {
            Ok(()) => {}
            Err(Errno::NOENT) => return self.put_again(name),
            Err(error) => return Err(error.into()),
        }
        let (out, mode) = self.held()?;
        if out.identity != put.0.identity {
            return self.give_back(name, inside, observe);
        }
        if mode != put.1 {
            // Set by the name, so it was meant for the file there now.
            // Its owner may be another one, and then it keeps its own.
            let _ = self.set_mode(name, mode);
        }
        if out != put.0 {
            // Written into meanwhile: those bytes are nowhere else.
            self.kept.store(true, Ordering::Relaxed);
            return Ok(());
        }
        self.unlink_held()
    }

    fn set_mode(&self, name: &OsStr, mode: Mode) -> Result<(), Errno> {
        let flags = OFlags::RDONLY
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC;
        let file = openat(&self.directory, name, flags, Mode::empty())?;
        fchmod(file, mode)
    }

    /// They removed the name. Their bytes come back all the same, unless
    /// they made a newer file.
    fn put_again(&self, name: &OsStr) -> io::Result<()> {
        match self.put_new(name) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                self.unlink_held()
            }
            result => result,
        }
    }
}

#[cfg(test)]
std::thread_local! {
    /// Refuse to swap, as a file system without it does.
    pub static PLAIN: core::cell::Cell<bool> =
        const { core::cell::Cell::new(false) };
}
