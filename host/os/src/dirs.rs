//! Where things go by default, so every argument has a value.

use alloc::string::String;

use super::{Error, backend};

/// Per-user runtime files such as the socket; created if missing.
///
/// # Errors
/// `Io` when it cannot be made; `Unsupported` without a backend.
pub fn runtime() -> Result<String, Error> {
    backend::runtime()
}

/// The config directory, selected without creating it.
///
/// ```
/// let directory = reovim_host::dirs::config();
/// if let Ok(directory) = directory {
///     assert!(!directory.is_empty());
/// }
/// ```
///
/// # Errors
/// `NotFound` when no base is available; `Unsupported` without a backend.
pub fn config() -> Result<String, Error> {
    backend::config()
}

/// The name this machine has on its network, as `hostname` prints it.
///
/// ```no_run
/// println!("on {}", reovim_host::dirs::host()?);
/// # Ok::<(), reovim_host::Error>(())
/// ```
///
/// # Errors
/// `NotFound` when it has none in UTF-8; `Unsupported` without a backend.
pub fn host() -> Result<String, Error> {
    backend::host()
}

/// The working directory.
///
/// # Errors
/// `Io` when there is none; `Unsupported` without a backend.
pub fn work() -> Result<String, Error> {
    backend::work()
}
