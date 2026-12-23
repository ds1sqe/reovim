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

/// The working directory.
///
/// # Errors
/// `Io` when there is none; `Unsupported` without a backend.
pub fn work() -> Result<String, Error> {
    backend::work()
}
