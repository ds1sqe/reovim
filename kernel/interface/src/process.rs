//! Grant-bound host process operations, injected by composition.
//!
//! Modules and Clients receive separate tables. Native details and grants
//! live in the adapter; no request can claim another caller's identity.
//! See `host/os/process.md` for bounds and lifecycle. Empty composition:
//!
//! ```
//! use reovim_kernel_interface::process::{Request, Unsupported, Processes};
//! let request = Request {
//!     program: "git".into(), args: alloc::vec![], cwd: alloc::vec![],
//!     env: alloc::vec![], deadline_ms: 0,
//! };
//! assert!(Unsupported.spawn(request).is_err());
//! # extern crate alloc;
//! ```

use alloc::{boxed::Box, string::String, vec::Vec};

/// Process refusal; a child exit is data, never an I/O error.
/// See the module example and [`Process::wait`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// No grant for the requested program, directory or environment.
    Denied,
    /// Malformed arguments or a per-call bound exceeded.
    Invalid,
    /// Admission or bounded retained storage is exhausted.
    NoSpace,
    /// The program was not found.
    NotFound,
    /// A native operation failed.
    Io,
    /// The selected backend has no process implementation.
    Unsupported,
    /// The process no longer accepts live I/O.
    Gone,
    /// The observer cancelled its process.
    Cancelled,
    /// The granted deadline expired.
    TimedOut,
}

/// Owned spawn input; see the module example.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    /// Composition's program grant key, never a shell command.
    pub program: String,
    /// Raw argument bytes, excluding `argv[0]`.
    pub args: Vec<Vec<u8>>,
    /// Absolute native working directory bytes.
    pub cwd: Vec<u8>,
    /// Explicit environment overrides, limited by the program grant.
    pub env: Vec<(Vec<u8>, Vec<u8>)>,
    /// Maximum lifetime; zero requests the grant's default policy.
    pub deadline_ms: u64,
}

/// Which output pipe to drain; see [`Process::read`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    /// The child's standard output.
    Out,
    /// The child's standard error.
    Err,
}

/// A nonblocking output read; Pending is distinct from EOF.
/// See [`Process::read`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Read {
    /// No bytes available yet.
    Pending,
    /// Owned bytes, at most the requested length.
    Data(Vec<u8>),
    /// Pipe EOF; buffered bytes have already been returned.
    Eof,
}

/// Retained terminal status; see [`Process::wait`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// Spawn or execution is still in progress.
    Running,
    /// Normal exit, including a nonzero code.
    Exited(i64),
    /// Termination by a native signal number.
    Signalled(u32),
    /// Spawn, I/O, cancellation or deadline failure.
    Failed(Error),
}

/// An owned observer; dropping requests cancellation without joining.
///
/// ```no_run
/// use reovim_kernel_interface::process::{Process, Stream, Read};
/// fn drain(process: &mut dyn Process) {
///     if let Ok(Read::Data(bytes)) = process.read(Stream::Out, 65536) {
///         assert!(!bytes.is_empty());
///     }
///     let _status = process.wait();
/// }
/// ```
pub trait Process {
    /// Queue at most 65,536 bytes. False consumes nothing: retry later.
    ///
    /// # Errors
    /// Invalid for oversized input, Gone after stdin closure or exit;
    /// native errors retain their cause. See the trait example.
    fn write(&mut self, bytes: &[u8]) -> Result<bool, Error>;

    /// Queue EOF after accepted writes; false means retry, nothing changed.
    ///
    /// # Errors
    /// Gone after exit; native errors propagate. See [`Process`].
    fn close_stdin(&mut self) -> Result<bool, Error>;

    /// Drain at most 65,536 bytes without waiting; zero length is Invalid.
    /// Buffered output remains drainable after exit, then EOF.
    ///
    /// # Errors
    /// Invalid for a bad length; native errors propagate. See [`Process`].
    fn read(&mut self, stream: Stream, len: u32) -> Result<Read, Error>;

    /// Observe retained status without waiting, including after exit.
    /// See [`Process`] for an example.
    fn wait(&mut self) -> Status;

    /// Request kill/reap without joining; completed status is preserved.
    /// See [`Process`] for the observer usage.
    fn cancel(&mut self);
}

/// A program/caller-granted spawn table, supplied by composition.
/// See the module example. Possession is authority, not a memory sandbox.
pub trait Processes {
    /// Admit work and return an observer before native spawn or waiting.
    ///
    /// # Errors
    /// Denied before admission for missing program/environment grants;
    /// native directory validation is reported through status. Invalid for
    /// malformed input, `NoSpace` for pressure, Unsupported without a host.
    /// Native spawn errors arrive through the observer's wait status.
    fn spawn(&self, request: Request) -> Result<Box<dyn Process>, Error>;
}

/// An empty composition binding; see the module example.
pub struct Unsupported;

impl Processes for Unsupported {
    fn spawn(&self, _: Request) -> Result<Box<dyn Process>, Error> {
        Err(Error::Unsupported)
    }
}
