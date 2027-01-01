//! Links that carry whole messages between two ends.
//!
//! What a name is, and how bytes are framed, checked or ordered below a
//! message, is the backend's own; the std backend names a Unix socket
//! path and frames each message with a `u32` length.

use alloc::vec::Vec;

use super::{Error, backend};

/// A rejected frame or a failure of its transport.
///
/// ```
/// use reovim_host::link::FrameError;
/// let io = FrameError::Host(reovim_host::Error::Io);
/// assert_ne!(FrameError::Invalid, io);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameError {
    /// A message exceeds the caller's frame bound.
    Invalid,
    /// A host operation failed.
    Host(Error),
}

impl From<Error> for FrameError {
    fn from(error: Error) -> Self {
        Self::Host(error)
    }
}

/// One listening end.
pub struct Listener(backend::Listener);

/// One connected end.
pub struct Link(backend::Link);

/// Listen at `name`; a socket that nobody answers at is replaced. Of those
/// that start at once one looks at a time, so a start waits up to 2 s for a
/// lock on the directory.
///
/// # Errors
/// `Exists` where someone answers, or has no room to; `Busy` while another
/// program keeps the lock; `Unsupported` for a name that is not a socket's,
/// or without a backend; else `NotFound`, `Denied` or `Io` from the host.
pub fn listen(name: &str) -> Result<Listener, Error> {
    backend::listen(name).map(Listener)
}

/// As [`listen`], for a name that no other process asks for. It waits for
/// nobody.
///
/// # Errors
/// As [`listen`], but never `Busy`.
///
/// ```
/// # #[cfg(feature = "std")] {
/// use reovim_host::link;
/// let name = format!("reovim-own-{}.sock", std::process::id());
/// let name = std::env::temp_dir().join(name);
/// let listener = link::listen_own(name.to_str().unwrap()).unwrap();
/// drop(listener);
/// std::fs::remove_file(name).unwrap();
/// # }
/// ```
pub fn listen_own(name: &str) -> Result<Listener, Error> {
    backend::listen_own(name).map(Listener)
}

/// The next link to `listener`, blocking.
///
/// # Errors
/// As [`listen`].
pub fn accept(listener: &Listener) -> Result<Link, Error> {
    backend::accept(&listener.0).map(Link)
}

/// A link to whoever listens at `name`.
///
/// # Errors
/// `NotFound` when nothing listens there; otherwise as [`listen`].
pub fn open(name: &str) -> Result<Link, Error> {
    backend::open(name).map(Link)
}

/// One whole message.
///
/// # Errors
/// `Invalid` above `limit`, without sending or closing the link;
/// `Host(Io)` when the other end is gone.
pub fn send(link: &Link, bytes: &[u8], limit: usize) -> Result<(), FrameError> {
    backend::send(&link.0, bytes, limit)
}

/// The next whole message, blocking.
///
/// # Errors
/// `Invalid` closes an over-bound link before allocating its payload;
/// `Host(Io)` when the other end is gone or a message is torn.
pub fn recv(link: &Link, limit: usize) -> Result<Vec<u8>, FrameError> {
    backend::recv(&link.0, limit)
}

/// End the link; the other end sees `Io`.
pub fn close(link: Link) {
    backend::close(link.0);
}

/// Interrupt both directions, including a blocking receive on another
/// thread. This does not wait for that thread or consume its link.
///
/// ```no_run
/// # fn run() -> Result<(), reovim_host::Error> {
/// let link = reovim_host::link::open("/tmp/editor.sock")?;
/// reovim_host::link::shutdown(&link)?;
/// # Ok(()) }
/// ```
///
/// # Errors
/// `Io` if shutdown fails; `Unsupported` without a backend.
pub fn shutdown(link: &Link) -> Result<(), Error> {
    backend::shutdown(&link.0)
}
