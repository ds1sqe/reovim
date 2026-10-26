//! Native binding of the Interface process operation table.
//!
//! Composition supplies one service per consumer, with explicit program,
//! directory and environment grants. No request supplies a caller identity.
//! See `host/os/process.md` for the full contract.

use alloc::{boxed::Box, string::String, vec::Vec};
use reovim_kernel_interface::process::{Error, Process, Processes, Request};

#[cfg(all(feature = "std", target_os = "linux"))]
mod hosted;

/// One program authorized by composition, never by a spawn request.
/// See [`Service::new`] for assembly.
#[derive(Clone)]
pub struct Program {
    /// The request's program key.
    pub name: String,
    /// Absolute executable path, resolved by composition.
    pub executable: Vec<u8>,
    /// Allowed working-directory roots; checked after canonicalization.
    pub directories: Vec<Vec<u8>>,
    /// Complete initial environment; other variables are cleared.
    pub environment: Vec<(Vec<u8>, Vec<u8>)>,
    /// Environment keys the consumer may override or add.
    pub override_keys: Vec<Vec<u8>>,
    /// Capture stdout as a bounded stream; false discards it natively.
    pub capture_stdout: bool,
    /// Capture stderr as a bounded stream; false discards it natively.
    pub capture_stderr: bool,
    /// Default/maximum lifetime in milliseconds; zero permits no deadline.
    pub deadline_ms: u64,
}

/// A consumer's separate native authority, injected at assembly.
///
/// ```
/// use reovim_host::process::Service;
/// let service = Service::new("client.clipboard", alloc::vec![], None);
/// # extern crate alloc;
/// ```
pub struct Service {
    _caller: String,
    #[cfg_attr(
        not(all(feature = "std", target_os = "linux")),
        allow(dead_code)
    )]
    programs: Vec<Program>,
    #[cfg_attr(
        not(all(feature = "std", target_os = "linux")),
        allow(dead_code)
    )]
    wake: Option<crate::wake::Sender>,
}

impl Service {
    /// Bind a trusted composition's program grants to this consumer.
    /// No constructor is exposed through Calls. See [`Service`].
    #[must_use]
    pub fn new(
        caller: &str,
        programs: Vec<Program>,
        wake: Option<crate::wake::Sender>,
    ) -> Self {
        Self { _caller: caller.into(), programs, wake }
    }
}

impl Processes for Service {
    fn spawn(&self, request: Request) -> Result<Box<dyn Process>, Error> {
        #[cfg(all(feature = "std", target_os = "linux"))]
        return hosted::spawn(self, request);
        #[cfg(not(all(feature = "std", target_os = "linux")))]
        {
            let _ = request;
            Err(Error::Unsupported)
        }
    }
}

#[cfg(all(test, not(all(feature = "std", target_os = "linux"))))]
#[test]
fn empty_backend_has_no_processes() {
    let service = Service::new("empty", Vec::new(), None);
    let request = Request {
        program: "unavailable".into(),
        args: Vec::new(),
        cwd: Vec::new(),
        env: Vec::new(),
        deadline_ms: 0,
    };
    assert!(matches!(service.spawn(request), Err(Error::Unsupported)));
}
