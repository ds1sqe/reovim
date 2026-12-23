//! The durable write and cleanup of an earlier stage have separate outcomes.

use super::{Error, Replacement, Staged, backend};
use alloc::string::String;
use alloc::vec::Vec;

/// A staged save failure. A retained copy belongs to the user.
///
/// ```
/// use reovim_host::{fs::StageError, Error};
/// let denied = StageError::from(Error::Denied);
/// assert_eq!(denied, StageError::Host(Error::Denied));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StageError {
    /// The host refused the save. See [`StageError`].
    Host(Error),
    /// The directory cannot hold a sibling copy. See [`super::start_copy`].
    NoTemporary(alloc::string::String),
    /// Path of the complete copy after a failed write in place.
    PartWritten(alloc::string::String),
    /// Mode restoration failed, with a recovery path if staged.
    ModeChanged(Option<alloc::string::String>),
    /// A pinned file has several hard links.
    OtherNames(alloc::string::String),
    /// The pinned file's owner could not be preserved.
    Owner,
    /// The pinned file's group could not be preserved.
    Group,
    /// The pinned file's mode could not be preserved.
    Mode,
    /// The file is not the one the save expects. Nothing was written
    /// over it. See [`super::Expected`].
    Changed,
}

impl From<Error> for StageError {
    fn from(error: Error) -> Self {
        Self::Host(error)
    }
}

impl From<StageError> for Error {
    fn from(error: StageError) -> Self {
        match error {
            StageError::Host(error) => error,
            StageError::OtherNames(_) => Self::Unsupported,
            _ => Self::Io,
        }
    }
}

impl Staged {
    /// Name of an earlier partial copy still present after success.
    ///
    /// ```no_run
    /// # fn example(mut job: reovim_host::fs::Staged) {
    /// if let Some(name) = job.partial() {
    ///     assert!(name.ends_with('~'));
    /// }
    /// # }
    /// ```
    #[must_use]
    pub fn partial(&self) -> Option<&str> {
        self.0.partial()
    }
}

impl Replacement {
    /// Name of an earlier partial copy still present after success.
    /// See [`Staged::partial`].
    #[must_use]
    pub fn partial(&self) -> Option<&str> {
        self.0.partial()
    }
}

/// Drain names for the log when the 64 pending cleanup slots overflow.
/// Displacing a directory handle leaves its partial copy on disk.
///
/// ```
/// for name in reovim_host::fs::take_dropped_partials() {
///     assert!(name.ends_with('~'));
/// }
/// ```
#[must_use]
pub fn take_dropped_partials() -> Vec<String> {
    backend::take_dropped_partials()
}
