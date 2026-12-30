#![no_std]
#![deny(unsafe_code)]
//! The machine, as plain functions. This is the only crate that knows
//! the host; everything above it stays `no_std` + alloc and calls in here.
//!
//! The backend is chosen at build time. Feature `std` binds the hosted
//! one; without it the empty backend links and answers `Unsupported`,
//! so a portable build has every symbol and no host. Another OS is
//! another backend file selected the same way.

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

#[cfg_attr(feature = "std", path = "hosted.rs")]
#[cfg_attr(not(feature = "std"), path = "empty.rs")]
mod backend;

pub mod job;
mod paste;
pub mod process;

/// Coalesced notifications that interrupt a host wait.
pub mod wake {
    use super::{Error, backend};

    /// A cloneable, nonblocking notifier. Notifications are not counted.
    /// Dropping the last sender closes the notification side.
    #[derive(Clone)]
    pub struct Sender(backend::WakeSender);

    /// Consume notifications directly or through [`super::term::poll_woken`].
    pub struct Receiver(pub(super) backend::WakeReceiver);

    /// Create a latched notification pair.
    ///
    /// ```no_run
    /// let (sender, receiver) = reovim_host::wake::pair()?;
    /// sender.notify()?;
    /// let _ = reovim_host::term::poll_woken(20, &receiver)?;
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// `Io` if creation fails; `Unsupported` on the empty backend.
    pub fn pair() -> Result<(Sender, Receiver), Error> {
        backend::wake_pair().map(|(send, recv)| (Sender(send), Receiver(recv)))
    }

    #[cfg(all(test, not(feature = "std")))]
    #[test]
    fn no_host_has_no_notification_pair() {
        assert!(matches!(pair(), Err(Error::Unsupported)));
        let mut receiver = Receiver(backend::WakeReceiver);
        assert_eq!(receiver.wait(0), Err(Error::Unsupported));
    }

    impl Receiver {
        /// Wait synchronously for and consume one coalesced notification.
        /// Returns false only after the timeout; zero checks without waiting.
        /// Use from an idle owner, never to join work on a presentation path.
        /// No terminal reader is required and no work runs in this call.
        ///
        /// # Errors
        /// `Io` for a closed or failed notifier; `Unsupported` without a host.
        pub fn wait(&mut self, ms: u64) -> Result<bool, Error> {
            self.0.wait(ms)
        }
    }

    impl Sender {
        /// Wake the receiver, coalescing with an unconsumed notification.
        ///
        /// # Errors
        /// `Io` if the receiver is gone; `Unsupported` without a backend.
        pub fn notify(&self) -> Result<(), Error> {
            self.0.notify()
        }
    }
}

#[cfg(feature = "std")]
mod counting;

/// What the host can say went wrong. Closed; a Driver maps it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotFound,
    Denied,
    Exists,
    /// A file operation found a directory at its destination.
    IsDirectory,
    /// No room for more work now, or the file has a writer. Nothing
    /// started; the same request can succeed later.
    Busy,
    /// Any other host failure.
    Io,
    /// The backend has no such operation.
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Dir,
}

mod stat;
pub use stat::Stat;

/// One child of a directory.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
}

/// The file system. Paths are UTF-8 and `/`-separated as the caller
/// gives them; the backend hands them on unchanged.
pub mod fs {
    use super::{Entry, Error, Stat, String, Vec, backend};

    /// A failed guarded source read.
    ///
    /// ```
    /// use reovim_host::fs::SourceError;
    /// assert!(matches!(SourceError::Stale, SourceError::Stale));
    /// ```
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum SourceError {
        /// The opened source changed in place.
        Stale,
        /// A native operation failed.
        Host(Error),
    }

    /// An opened source identity, independent of later path replacement.
    ///
    /// ```no_run
    /// let mut source = reovim_host::fs::Source::open("file")?;
    /// let bytes = source.read(0, 16)?;
    /// # Ok::<(), reovim_host::fs::SourceError>(())
    /// ```
    pub struct Source(backend::Source);

    impl Source {
        /// Open one regular file and capture its length without reading it.
        /// Linux opens without blocking on a FIFO, validates the descriptor,
        /// then restores blocking reads. Other backends keep their behavior.
        ///
        /// # Errors
        /// Host errors, or Unsupported without a hosted backend.
        /// See [`Source`] for an example.
        pub fn open(path: &str) -> Result<Self, SourceError> {
            backend::Source::open(path).map(Self)
        }

        /// The captured length; see [`Source`] for an example.
        #[must_use]
        pub fn len(&self) -> u64 {
            self.0.len()
        }

        /// Whether the captured source is empty; see [`Source`].
        #[must_use]
        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }

        /// Read at most 65,536 bytes, fenced by descriptor metadata.
        /// A changed source remains Stale on subsequent reads. A read
        /// that meets a rename or removal of the file already under way
        /// waits for it to end, as the old bytes stay readable then.
        /// Of a file over 64 MiB, Linux also says what happened: a new
        /// mode, owner, name or time then leaves the source readable.
        ///
        /// # Errors
        /// Stale on detected mutation, Host for native failures or an
        /// oversized read. See [`Source`] for an example.
        pub fn read(
            &mut self,
            at: u64,
            len: usize,
        ) -> Result<Vec<u8>, SourceError> {
            self.0.read(at, len)
        }
    }

    /// An owned background replacement; dropping it never waits.
    ///
    /// ```no_run
    /// use reovim_host::fs;
    /// let mut write = fs::start_replace(
    ///     "file", b"saved".to_vec(), fs::Expected::Any, None,
    /// )?;
    /// let _completion = write.poll();
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    pub struct Replacement(backend::Replacement);

    impl Replacement {
        /// Collect completion without waiting; `None` means still running.
        /// Repeated polls retain the same outcome.
        ///
        /// See [`start_replace`] for an example.
        pub fn poll(&mut self) -> Option<Result<(), Error>> {
            self.poll_written().map(|r| r.map(drop).map_err(Error::from))
        }

        /// Metadata of the bytes installed by this job, taken from its
        /// descriptor before another writer can replace the path.
        ///
        /// ```no_run
        /// # fn example(mut job: reovim_host::fs::Replacement) {
        /// if let Some(Ok(file)) = job.poll_written() {
        ///     assert_eq!(file.kind, reovim_host::Kind::File);
        /// }
        /// # }
        /// ```
        pub fn poll_written(&mut self) -> Option<Result<Stat, StageError>> {
            self.0.poll()
        }
    }

    /// Start a durable replacement using owned bytes on a host worker.
    ///
    /// One replacement per canonical path may run at once, including
    /// synchronous replacements. No Kernel or Client context is moved.
    /// A worker waits for a dropped, unsealed stage to finish cleanup.
    /// If the name then resolves elsewhere, it reports [`Error::NotFound`].
    /// The hosted backend retains at most 64 workers, including those
    /// whose observers have closed. The size of `bytes` does not count:
    /// the caller has them already, whether the write waits or runs.
    ///
    /// `over` is what the save may write over. `wake` is told when the
    /// write ends.
    ///
    /// See [`Replacement`] for an example.
    ///
    /// # Errors
    /// `Busy` if the path has a writer or no worker is free; otherwise as
    /// [`replace`]. `Unsupported` without a hosted backend.
    pub fn start_replace(
        path: &str,
        bytes: Vec<u8>,
        over: Expected,
        wake: Option<super::wake::Sender>,
    ) -> Result<Replacement, Error> {
        backend::start_replace(path, bytes, over, wake).map(Replacement)
    }

    /// Wait at process exit for installs and discarded stages to finish.
    /// Stop admitting work and drop all producers first.
    ///
    /// ```no_run
    /// use reovim_host::fs;
    /// let mut copy = fs::start_new("note", 0, None)?;
    /// assert!(copy.seal()?);
    /// drop(copy);
    /// fs::finish_saves();
    /// assert_eq!(fs::stat("note")?.len, 0);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    pub fn finish_saves() {
        #[cfg(feature = "std")]
        backend::finish_saves();
    }

    mod completion;
    pub use completion::{StageError, take_dropped_partials};
    mod expected;
    pub use expected::Expected;
    #[cfg(feature = "test-hold")]
    pub(crate) mod hold;
    #[cfg(feature = "test-hold")]
    pub use hold::{HeldSave, hold_save, hold_swap};

    /// A bounded staged replacement; see [`start_staged`].
    pub struct Staged(backend::Staged);

    impl Staged {
        /// Observe completion without waiting; see [`start_staged`].
        pub fn poll(&mut self) -> Option<Result<(), Error>> {
            self.poll_written().map(|r| r.map(drop).map_err(Error::from))
        }

        /// Metadata of the bytes installed by this job, taken from its
        /// descriptor before another writer can replace the path.
        ///
        /// ```no_run
        /// # fn example(mut job: reovim_host::fs::Staged) {
        /// if let Some(Ok(file)) = job.poll_written() {
        ///     assert_eq!(file.kind, reovim_host::Kind::File);
        /// }
        /// # }
        /// ```
        pub fn poll_written(&mut self) -> Option<Result<Stat, StageError>> {
            self.0.poll()
        }

        /// Submit at most 65,536 ordered bytes; false consumes nothing.
        /// See [`start_staged`].
        ///
        /// # Errors
        /// Io for invalid offsets/lengths, a sealed stage or a failed worker;
        /// Unsupported without a backend.
        pub fn write(&mut self, at: u64, bytes: &[u8]) -> Result<bool, Error> {
            self.0.write(at, bytes)
        }

        /// Seal the exact length; false means retry without sealing.
        /// See [`start_staged`].
        ///
        /// # Errors
        /// Io for an incomplete stage or failed worker; Unsupported without
        /// a backend. An accepted seal continues after this observer closes.
        pub fn seal(&mut self) -> Result<bool, Error> {
            self.0.seal()
        }
    }

    /// Start a bounded stream into the existing durable replacement owner.
    ///
    /// Linked targets and unavailable sibling temporaries are Unsupported;
    /// this path never overwrites a retained source inode in place. A
    /// worker's queue holds at most 256 KiB.
    /// Dropping an unsealed stage cancels it without waiting. The next
    /// worker waits for cleanup as in [`start_replace`]. A live or sealed
    /// stage keeps the name until its worker finishes.
    /// `over` is what the save may write over.
    /// `wake` is told each time the writer takes a part, which is when
    /// the next one can go, and when the write ends.
    ///
    /// ```no_run
    /// use reovim_host::fs::{Expected, start_staged};
    /// let mut job = start_staged("file", 3, Expected::Any, None)?;
    /// if job.write(0, b"new")? { let _sealed = job.seal()?; }
    /// let _completion = job.poll();
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// Busy as in [`start_replace`]; Unsupported without a
    /// backend. Destination failures arrive through poll.
    pub fn start_staged(
        path: &str,
        length: u64,
        over: Expected,
        wake: Option<super::wake::Sender>,
    ) -> Result<Staged, Error> {
        backend::start_staged(path, length, over, wake).map(Staged)
    }

    /// Stage beside the resolved file.
    ///
    /// After seal, replace it by rename
    /// when that preserves links, owner, group and mode. Otherwise write
    /// in place. Use [`Staged::poll_written`] for the recovery path on
    /// failure and [`start_staged`] for a pinned source.
    ///
    /// ```no_run
    /// let mut job = reovim_host::fs::start_copy("alias", 3, None)?;
    /// assert!(job.write(0, b"new")?);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// As [`start_staged`]. A missing link destination is [`Error::NotFound`].
    pub fn start_copy(
        path: &str,
        length: u64,
        wake: Option<super::wake::Sender>,
    ) -> Result<Staged, Error> {
        backend::start_copy(path, length, wake).map(Staged)
    }

    /// Stage a new file. A concurrent creation fails installation with
    /// [`Error::Exists`] and preserves the other file.
    ///
    /// ```no_run
    /// let mut job = reovim_host::fs::start_new("copy", 3, None)?;
    /// assert!(job.write(0, b"new")?);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// As [`start_staged`].
    pub fn start_new(
        path: &str,
        length: u64,
        wake: Option<super::wake::Sender>,
    ) -> Result<Staged, Error> {
        backend::start_new(path, length, wake).map(Staged)
    }

    /// The children of `dir`. Names that are not UTF-8 are skipped.
    ///
    /// # Errors
    /// `NotFound`, `Denied` or `Io` from the host; `Unsupported` without
    /// a backend.
    pub fn list(dir: &str) -> Result<Vec<Entry>, Error> {
        backend::list(dir)
    }

    /// A bounded names-only listing refusal.
    #[derive(Debug)]
    pub enum NamesError {
        /// The host refused an operation.
        Host(Error),
        /// The entry or UTF-8 name byte bound was exceeded.
        NoSpace,
    }

    /// UTF-8 names without reading metadata for every entry.
    /// Non-UTF-8 names are omitted, as in [`list`]. Entry and name-byte
    /// bounds refuse the whole listing rather than silently trimming it.
    ///
    /// # Errors
    /// Host failures or exceeded bounds.
    pub fn names(
        dir: &str,
        entries: usize,
        bytes: usize,
    ) -> Result<Vec<alloc::string::String>, NamesError> {
        backend::names(dir, entries, bytes)
    }

    /// Metadata for a regular file or directory. Other kinds are None, and
    /// so is a link that leads to itself.
    ///
    /// # Errors
    /// Native metadata failures, including a missing path.
    pub fn metadata(path: &str) -> Result<Option<Stat>, Error> {
        backend::metadata(path)
    }

    /// Metadata for an existing regular file, without following symlinks.
    /// Missing paths and all other kinds are None.
    ///
    /// # Errors
    /// Other native metadata failures.
    pub fn regular(path: &str) -> Result<Option<Stat>, Error> {
        backend::regular(path)
    }

    /// Kind, length and modification time of `path`.
    ///
    /// # Errors
    /// As [`list`].
    pub fn stat(path: &str) -> Result<Stat, Error> {
        backend::stat(path)
    }

    /// The absolute name of what `path` leads to, no part of it a link.
    ///
    /// ```no_run
    /// assert_eq!(reovim_host::fs::resolved("/usr/..")?, "/");
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// As [`list`]; `Io` when the name is not UTF-8.
    pub fn resolved(path: &str) -> Result<String, Error> {
        backend::resolved(path)
    }

    /// One opened file read to EOF. Atomic pathname replacement selects
    /// either file; concurrent in-place writes are not a snapshot.
    ///
    /// ```
    /// fn load(path: &str) -> Result<Vec<u8>, reovim_host::Error> {
    ///     reovim_host::fs::read_all(path)
    /// }
    /// ```
    ///
    /// # Errors
    /// As [`read`], including `Io` for a directory.
    pub fn read_all(path: &str) -> Result<Vec<u8>, Error> {
        backend::read_all(path)
    }

    /// Up to `len` bytes of the file at `path` from offset `at`; fewer
    /// at the end.
    ///
    /// # Errors
    /// As [`list`].
    pub fn read(path: &str, at: u64, len: usize) -> Result<Vec<u8>, Error> {
        backend::read(path, at, len)
    }

    /// Write `bytes` at offset `at` and end the file there, making the
    /// file when there is none. Returns the count written.
    ///
    /// # Errors
    /// As [`list`].
    pub fn write(path: &str, at: u64, bytes: &[u8]) -> Result<usize, Error> {
        backend::write(path, at, bytes)
    }

    /// Follow symlinks and sync a sibling before replacing a file.
    /// Shared files require a sibling for recovery. A plain file can
    /// still be written in place without one, risking partial bytes.
    /// ```no_run
    /// reovim_host::fs::replace("file", b"saved")?;
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// As [`list`].
    pub fn replace(path: &str, bytes: &[u8]) -> Result<(), Error> {
        backend::replace(path, bytes)
    }

    /// A new empty file at `path`.
    ///
    /// # Errors
    /// `Exists` when there already is one; otherwise as [`list`].
    pub fn create(path: &str) -> Result<(), Error> {
        backend::create(path)
    }

    /// A new empty directory at `path`; its parent must be there.
    ///
    /// # Errors
    /// `Exists` when the name is taken, `NotFound` when the parent is
    /// not there; otherwise as [`list`].
    pub fn mkdir(path: &str) -> Result<(), Error> {
        backend::mkdir(path)
    }

    /// The file at `path` is gone.
    ///
    /// # Errors
    /// As [`list`].
    pub fn remove(path: &str) -> Result<(), Error> {
        backend::remove(path)
    }
}

/// What the host's allocator has handed out. Without a backend there
/// is no allocator to count, and the three are 0.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Heap {
    /// Bytes handed out and not given back.
    pub live: u64,
    /// The largest `live` ever reached.
    pub peak: u64,
    /// Allocations made since the process began.
    pub allocs: u64,
}

/// The process heap, as the allocator counts it.
pub mod mem {
    use super::{Heap, backend};

    /// What the allocator has handed out now.
    #[must_use]
    pub fn heap() -> Heap {
        backend::heap()
    }
}

/// Time, in the same units as [`Stat::mtime`].
pub mod clock {
    use super::backend;

    /// Now. The empty backend answers 0.
    #[must_use]
    pub fn now() -> u64 {
        backend::now()
    }

    /// Monotonic nanoseconds since a process-local origin, independent
    /// of wall-clock changes. The empty backend answers 0.
    ///
    /// ```
    /// let before = reovim_host::clock::monotonic();
    /// assert!(reovim_host::clock::monotonic() >= before);
    /// ```
    #[must_use]
    pub fn monotonic() -> u64 {
        backend::monotonic()
    }

    /// Host-wide monotonic nanoseconds, comparable across local processes.
    ///
    /// Linux uses `CLOCK_MONOTONIC`. Values from another machine or boot
    /// are not comparable; this is not a wall-clock timestamp.
    ///
    /// ```no_run
    /// let before = reovim_host::clock::monotonic_absolute()?;
    /// let after = reovim_host::clock::monotonic_absolute()?;
    /// assert!(after >= before);
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// `Unsupported` outside Linux hosted builds; `Io` on clock failure.
    pub fn monotonic_absolute() -> Result<u64, super::Error> {
        backend::monotonic_absolute()
    }

    /// CPU nanoseconds consumed by this thread, excluding descheduling.
    /// Available on the Linux hosted backend; never substitutes wall time.
    ///
    /// # Errors
    /// `Unsupported` without that backend, or `Io` on clock failure.
    pub fn thread_cpu() -> Result<u64, super::Error> {
        backend::thread_cpu()
    }
}

/// Links that carry whole messages between two ends.
///
/// What a name is, and how bytes are framed, checked or ordered below a
/// message, is the backend's own; the std backend names a Unix socket
/// path and frames each message with a `u32` length.
pub mod link {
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

    /// Listen at `name`; a stale name from an earlier run is replaced.
    ///
    /// # Errors
    /// `Denied` or `Io` from the host; `Unsupported` without a backend.
    pub fn listen(name: &str) -> Result<Listener, Error> {
        backend::listen(name).map(Listener)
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
    pub fn send(
        link: &Link,
        bytes: &[u8],
        limit: usize,
    ) -> Result<(), FrameError> {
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
}

/// The terminal: raw mode on the alternate screen, keys and size.
///
/// Drawing is the caller's, as bytes on stdout. Whatever way the
/// process leaves, the terminal is as it was found: [`term::leave`] runs
/// from a panic hook. SIGTERM, SIGHUP and an external SIGINT in raw mode
/// end the key wait so the caller's loop can leave.
pub mod term {
    use super::{Error, backend};

    pub use super::paste::{PASTE, Paste, Refused};

    /// One key, decoded. Control and a letter is `Ctrl` with the
    /// letter in lower case.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Key {
        Char(char),
        Enter,
        /// Shift and Enter, when reported distinctly by the terminal.
        ShiftEnter,
        /// Control and Enter, when reported distinctly by the terminal.
        CtrlEnter,
        Tab,
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        Ctrl(char),
        Esc,
        /// Alt and a char, as typed.
        Alt(char),
    }

    /// What the terminal gave: a key, or the terminal having taken a
    /// new shape, which [`size`] then says.
    #[derive(Debug, Eq, PartialEq)]
    pub enum Event {
        Key(Key),
        /// Text the terminal marked as pasted, whole; see [`Paste`].
        Paste(Paste),
        /// A terminal pointer packet; see [`Pointer`].
        Pointer(Pointer),
        Resize,
    }

    /// A decoded pointer packet, without Client identity or geometry.
    ///
    /// ```
    /// use reovim_host::term::{Event, Pointer};
    /// let point = Pointer {
    ///     row: 2, col: 4, action: 1, button: 1, modifiers: 0,
    ///     dy: 0, dx: 0,
    /// };
    /// assert!(matches!(Event::Pointer(point), Event::Pointer(_)));
    /// ```
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Pointer {
        /// Zero-based terminal row; see the type example.
        pub row: u16,
        /// Zero-based terminal column; see the type example.
        pub col: u16,
        /// Move/press/release/wheel are 0/1/2/3; see the type example.
        pub action: u8,
        /// None/left/middle/right are 0/1/2/3; see the type example.
        pub button: u8,
        /// Shift/control/alt bits are 1/2/4; see the type example.
        pub modifiers: u8,
        /// Signed vertical wheel steps, positive down; see the type example.
        pub dy: i64,
        /// Signed horizontal wheel steps, positive right; see the type example.
        pub dx: i64,
    }

    /// Ask for the mouse, with SGR coordinates, and for marked pastes.
    ///
    /// [`leave`] ends both while restoring the terminal. A stop and a
    /// continue of the process keep them. Without this a paste comes as
    /// the keys it would be when typed, as it does from a terminal that
    /// marks none.
    ///
    /// ```no_run
    /// reovim_host::term::capture(true).unwrap();
    /// reovim_host::term::capture(false).unwrap();
    /// ```
    ///
    /// # Errors
    /// `Io` from the terminal, `Unsupported` without a hosted backend.
    pub fn capture(enabled: bool) -> Result<(), Error> {
        backend::capture(enabled)
    }

    /// Whether stdin is a terminal. The empty backend says no.
    #[must_use]
    pub fn is_tty() -> bool {
        backend::is_tty()
    }

    /// Whether stdout is a terminal: whether a listing may lay itself
    /// out in columns, and color may be written. The empty backend
    /// says no.
    #[must_use]
    pub fn is_tty_out() -> bool {
        backend::is_tty_out()
    }

    /// Raw mode on the alternate screen: keys arrive one by one,
    /// nothing is echoed, and output lines need `\r\n`. The first call
    /// installs the panic hook and the signal handlers.
    ///
    /// # Errors
    /// `Io` from the host; `Unsupported` without a backend.
    pub fn enter() -> Result<(), Error> {
        backend::enter()
    }

    /// The terminal as it was before [`enter`], the cursor shown in
    /// the shape the terminal chooses; twice is fine.
    ///
    /// # Errors
    /// As [`enter`].
    pub fn leave() -> Result<(), Error> {
        backend::leave()
    }

    /// Whether SIGTERM, SIGHUP or a raw session's SIGINT arrived.
    /// [`poll`] answers `None` at once from then on.
    #[must_use]
    pub fn stopped() -> bool {
        backend::stopped()
    }

    /// Catch SIGINT from here on.
    ///
    /// Ctrl-C on a cooked terminal then sets the flag [`interrupted`]
    /// takes instead of killing the process. In raw mode Ctrl-C is a
    /// key and an external SIGINT sets [`stopped`].
    pub fn catch_interrupt() {
        backend::catch_interrupt();
    }

    /// Whether SIGINT arrived since the last call, which takes it.
    /// Always false without [`catch_interrupt`].
    #[must_use]
    pub fn interrupted() -> bool {
        backend::interrupted()
    }

    /// Put back the SIGINT that [`interrupted`] took, for a wait behind it.
    pub fn interrupt_again() {
        backend::interrupt_again();
    }

    /// The next event within `ms` milliseconds, or `None`. Anything
    /// that is neither a key nor a resize, or a signal, ends the wait
    /// early with `None`.
    ///
    /// # Errors
    /// As [`enter`].
    pub fn poll(ms: u64) -> Result<Option<Event>, Error> {
        backend::poll(ms)
    }

    /// As [`poll`], also returning early for a latched notification.
    /// Input has priority when both are ready. After a wake, the owner
    /// services its work before waiting again.
    ///
    /// # Errors
    /// As [`poll`], or `Io` if the notification channel has closed.
    pub fn poll_woken(
        ms: u64,
        wake: &super::wake::Receiver,
    ) -> Result<Option<Event>, Error> {
        backend::poll_woken(ms, &wake.0)
    }

    /// How often [`poll`] was called: a wait that began at one count
    /// and is still there has kept its thread from the keys.
    ///
    /// ```
    /// let asked = reovim_host::term::asked();
    /// let _ = reovim_host::term::poll(0);
    /// assert!(reovim_host::term::asked() > asked);
    /// ```
    #[must_use]
    pub fn asked() -> u64 {
        backend::asked()
    }

    /// Called again and again by a wait that keeps its thread from
    /// [`poll`].
    ///
    /// The first call puts `words` on the last row. True, and
    /// [`stopped`] is set, once Ctrl-C was typed twice in a row since
    /// then; on a cooked terminal, once SIGINT arrived. All input stays
    /// in order for [`poll`], whose next answer is a resize, so that
    /// the owner draws over the words.
    ///
    /// # Errors
    /// `Io` from the host; `Unsupported` without a backend.
    pub fn unanswered(words: &str) -> Result<bool, Error> {
        backend::unanswered(words)
    }

    /// Columns and rows.
    ///
    /// # Errors
    /// As [`enter`].
    pub fn size() -> Result<(u16, u16), Error> {
        backend::size()
    }
}

/// Loadable code: a `.rvm` file is a shared object with one exported
/// symbol, `rv_module_entry`. Loading runs its initializers; the caller
/// trusts the file.
pub mod native {
    use core::ffi::c_void;

    use super::{Error, backend};

    /// One loaded file, closed on drop.
    pub struct Library(backend::Library);

    /// Load `path`.
    ///
    /// # Errors
    /// `NotFound` when there is no such file, `Io` when the loader
    /// refuses it; `Unsupported` without a backend.
    pub fn load(path: &str) -> Result<Library, Error> {
        backend::load(path).map(Library)
    }

    /// The address of `rv_module_entry` in `library`.
    ///
    /// # Errors
    /// `Unsupported` when the file exports no such symbol.
    pub fn entry(library: &Library) -> Result<*const c_void, Error> {
        symbol(library, c"rv_module_entry")
    }

    /// A named, trusted native entry; the library must outlive its use.
    ///
    /// ```no_run
    /// let library = reovim_host::native::load("module.rvm")?;
    /// let _entry = reovim_host::native::symbol(&library,
    ///     c"rv_module_bind_jobs")?;
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    ///
    /// # Errors
    /// `Unsupported` when the symbol or native backend is absent.
    pub fn symbol(
        library: &Library,
        name: &core::ffi::CStr,
    ) -> Result<*const c_void, Error> {
        backend::symbol(&library.0, name)
    }
}

pub mod dirs;

#[cfg(all(test, not(feature = "std")))]
mod empty_tests {
    #[test]
    fn config_and_whole_file_read_are_unsupported_without_a_backend() {
        assert_eq!(super::dirs::config(), Err(super::Error::Unsupported));
        assert_eq!(super::fs::read_all("init"), Err(super::Error::Unsupported));
    }
}

/// Context-bearing provider executors; separate from owned host jobs.
/// See [`provider::owner`] for construction on a dedicated owner.
#[cfg(feature = "std")]
pub mod provider;
