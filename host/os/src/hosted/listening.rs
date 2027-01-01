//! Taking a name to listen at, from nobody who still answers there.

use std::fs::{File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};

use super::{Listener, temporary};
use crate::Error;

/// How long a start waits for its turn. One before it needs no time to
/// speak of, so a longer wait is for a program that will not let go.
const TURN: Duration = Duration::from_secs(2);

pub fn listen(name: &str) -> Result<Listener, Error> {
    let path = Path::new(name);
    // Two that start at once would both find a dead socket, and the later
    // one would take the name from the other. So they look in turn. Where
    // the directory cannot be read or its file system has no locks, the
    // look is all there is.
    let directory = File::open(temporary::directory(path)).ok();
    directory.as_ref().map_or(Ok(()), turn)?;
    bound(path)
}

pub fn listen_own(name: &str) -> Result<Listener, Error> {
    bound(Path::new(name))
}

fn turn(directory: &File) -> Result<(), Error> {
    let end = Instant::now() + TURN;
    while matches!(directory.try_lock(), Err(TryLockError::WouldBlock)) {
        if Instant::now() >= end {
            return Err(Error::Busy);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn bound(path: &Path) -> Result<Listener, Error> {
    let listener = match UnixListener::bind(path) {
        Err(error) if error.kind() == ErrorKind::AddrInUse => {
            unanswered(path)?;
            gone(std::fs::remove_file(path))?;
            UnixListener::bind(path)?
        }
        bound => bound?,
    };
    Ok(Listener(listener))
}

/// A server that ends removes its name itself, maybe just before this.
fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Whether `path` may be taken: a socket that nobody listens at, or a link
/// that leads nowhere.
fn unanswered(path: &Path) -> Result<(), Error> {
    let other = |found: std::fs::Metadata| !found.file_type().is_socket();
    if std::fs::metadata(path).is_ok_and(other) {
        return Err(Error::Unsupported);
    }
    match asked(path) {
        // Somebody listens, but has no room for one more that asks.
        Ok(()) | Err(Errno::AGAIN) => Err(Error::Exists),
        Err(Errno::CONNREFUSED | Errno::NOENT) => Ok(()),
        Err(error) => Err(io::Error::from(error).into()),
    }
}

/// Connect, but do not wait where the queue of the listener is full.
fn asked(path: &Path) -> rustix::io::Result<()> {
    let address = SocketAddrUnix::new(path)?;
    let (family, kind) = (AddressFamily::UNIX, SocketType::STREAM);
    let socket = rustix::net::socket(family, kind, None)?;
    rustix::io::ioctl_fionbio(&socket, true)?;
    rustix::net::connect(&socket, &address)
}
