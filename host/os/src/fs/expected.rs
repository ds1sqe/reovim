//! Whether a file is still the one a save was made for.

use crate::{Kind, Stat};

/// What a save may write over. The writer looks after its copy is
/// synced, right before it puts the copy in place.
///
/// ```no_run
/// use reovim_host::fs::{self, Expected, StageError};
/// let opened = Expected::Same(fs::stat("file")?);
/// let mut save =
///     fs::start_replace("file", b"mine".to_vec(), opened, None)?;
/// fs::replace("file", b"theirs")?;
/// if let Some(Err(refused)) = save.poll_written() {
///     assert_eq!(refused, StageError::Changed);
/// }
/// # Ok::<(), reovim_host::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Expected {
    /// Whatever is there.
    Any,
    /// No file: one made since is somebody else's.
    Missing,
    /// This file, with these bytes.
    Same(Stat),
}

impl Expected {
    /// Whether the save would write over something else. What is no file
    /// refuses the save by itself.
    ///
    /// ```no_run
    /// use reovim_host::fs::{self, Expected};
    /// assert!(Expected::Missing.changed(&fs::stat("file")?));
    /// # Ok::<(), reovim_host::Error>(())
    /// ```
    #[must_use]
    pub fn changed(&self, now: &Stat) -> bool {
        now.kind == Kind::File
            && match self {
                Self::Any => false,
                Self::Missing => true,
                Self::Same(opened) => !opened.same_content(now),
            }
    }
}
