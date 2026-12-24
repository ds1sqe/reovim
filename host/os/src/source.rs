//! A pinned descriptor and metadata fences; no whole-file read or mapping.

use std::fs::{File, Metadata};
use std::os::unix::fs::{FileExt, MetadataExt};

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::Error;
use crate::fs::SourceError;

#[path = "source/watch.rs"]
mod watch;
use watch::{Told, Watch};

/// A longer file is watched for writes. Text reads a shorter one whole and
/// closes it at once, and ending a watch takes the kernel milliseconds.
const WATCHED: u64 = 64 << 20;

pub struct Source {
    file: File,
    watch: Option<Watch>,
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

/// Wait for a rename or removal of this file that has already begun.
///
/// Either one changes the old file's ctime before its name moves, on btrfs
/// by milliseconds and more than once; until then it looks like a change of
/// the bytes. Both hold the directory until the name has moved, and listing
/// a directory waits for its holder. A directory that cannot be listed is
/// not waited for: the change is then judged as it stands.
fn settle(path: &str) {
    // The name may be a link to a file in another directory.
    if let Ok(target) = std::fs::canonicalize(path)
        && let Some(directory) = target.parent()
        && let Ok(mut entries) = std::fs::read_dir(directory)
    {
        let _ = entries.next();
    }
}

impl Source {
    pub fn open(path: &str) -> Result<Self, SourceError> {
        let file = opened(path).map_err(host)?;
        let seen = file.metadata().map_err(host)?;
        if !seen.is_file() {
            return Err(SourceError::Host(Error::Unsupported));
        }
        let watch =
            (seen.len() > WATCHED).then(|| Watch::start(&file)).flatten();
        #[cfg(target_os = "linux")]
        blocking(&file).map_err(host)?;
        Ok(Self {
            file,
            watch,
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
        // Events first: a write that comes between stays in the queue for
        // the next look, and its time is in the metadata already.
        let mut told = self.watch.as_mut().map_or(Told::Nothing, Watch::take);
        #[cfg(all(test, target_os = "linux"))]
        tests::meanwhile();
        let mut now = self.file.metadata().map_err(host)?;
        let mut moved = false;
        let unsettled = content(&self.seen, &now) && changed(&self.seen, &now);
        if unsettled && !self.detached {
            settle(&self.path);
            // Look at the name first: once it has moved, the rename is over
            // and gives the old file no further ctime.
            moved = self.moved(&now)?;
            now = self.file.metadata().map_err(host)?;
        }
        if unsettled
            && told == Told::Nothing
            && let Some(watch) = &mut self.watch
        {
            told = watch.wait();
            now = self.file.metadata().map_err(host)?;
        }
        // Nothing explains a new mtime or size: a write may have come with
        // whatever else was told.
        self.stale = !content(&self.seen, &now)
            || !told.keeps(changed(&self.seen, &now), moved);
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

#[cfg(target_os = "linux")]
const NONBLOCK: i32 = 0x800;

#[cfg(target_os = "linux")]
fn opened(path: &str) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    // Inspect the opened descriptor: a pathname stat would race replacement.
    File::options().read(true).custom_flags(NONBLOCK).open(path)
}

#[cfg(not(target_os = "linux"))]
fn opened(path: &str) -> std::io::Result<File> {
    // Other backends retain their existing native open behavior.
    File::open(path)
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn blocking(file: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd as _;
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    const GET_FLAGS: i32 = 3;
    const SET_FLAGS: i32 = 4;
    let fd = file.as_raw_fd();
    // SAFETY: the owned regular descriptor stays live; these commands only
    // read/update its status flags, preserving every flag except NONBLOCK.
    let flags = unsafe { fcntl(fd, GET_FLAGS) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: SET_FLAGS takes this integer flag word, with the same live fd.
    if unsafe { fcntl(fd, SET_FLAGS, flags & !NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::cell::RefCell;
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::{File, Source, WATCHED};

    std::thread_local! {
        /// Gets a new mode during the next look.
        static CHANGED: RefCell<Option<PathBuf>> =
            const { RefCell::new(None) };
    }

    pub fn meanwhile() {
        if let Some(path) = CHANGED.take() {
            let mode = Permissions::from_mode(0o600);
            std::fs::set_permissions(path, mode).unwrap();
        }
    }

    /// A look that takes the event but keeps the old time finds no reason
    /// for the new one later.
    #[test]
    fn a_new_mode_during_a_look_is_no_change_of_the_bytes() {
        let name = std::format!("reovim-look-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        File::create(&path).unwrap().set_len(WATCHED + 1).unwrap();
        let mut source = Source::open(path.to_str().unwrap()).unwrap();
        CHANGED.replace(Some(path.clone()));
        let looks = [(); 3].map(|()| source.read(0, 1).is_ok());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(looks, [true; 3]);
    }
}
