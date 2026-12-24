//! The text of one paste, and how much of it waits.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

/// The most bytes one paste holds.
pub const PASTE: usize = 15 << 20;

/// The most bytes of pastes that wait at once. A person who pastes behind
/// long work fills no memory.
const WAITING: usize = 4 * PASTE;

static HELD: AtomicUsize = AtomicUsize::new(0);

/// Why a paste gives no text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// Over [`PASTE`] bytes, alone or with the pastes that still wait.
    Long,
    /// Not UTF-8.
    Text,
    /// Its end did not come, and a person pressed Ctrl-C. Keys are part of
    /// it until there is a pause.
    GivenUp,
}

/// The text of one paste, every line end a `\n`, or why there is none.
///
/// ```
/// use reovim_host::term::{Paste, Refused};
/// assert_eq!(Paste::new(b"a\r\nb\rc".into()).text(), Ok("a\nb\nc"));
/// assert_eq!(Paste::new(b"\xff".into()).text(), Err(Refused::Text));
/// ```
#[derive(Debug, Eq, PartialEq)]
pub struct Paste(Result<String, Refused>);

impl Paste {
    /// The paste of `bytes`, as the terminal sent them.
    #[must_use]
    pub fn new(bytes: Vec<u8>) -> Self {
        if bytes.len() > PASTE {
            return Self(Err(Refused::Long));
        }
        let Ok(mut text) = String::from_utf8(bytes) else {
            return Self(Err(Refused::Text));
        };
        if text.contains('\r') {
            text = text.replace("\r\n", "\n").replace('\r', "\n");
        }
        let before = HELD.fetch_add(text.len(), Ordering::Relaxed);
        let paste = Self(Ok(text));
        // Dropped, it gives back what it added.
        if before > WAITING - PASTE {
            Self::refused(Refused::Long)
        } else {
            paste
        }
    }

    /// A paste of which no text is kept.
    ///
    /// ```
    /// use reovim_host::term::{Paste, Refused};
    /// let paste = Paste::refused(Refused::GivenUp);
    /// assert_eq!(paste.text(), Err(Refused::GivenUp));
    /// ```
    #[must_use]
    pub const fn refused(why: Refused) -> Self {
        Self(Err(why))
    }

    /// The text, or why it was refused; see the type example.
    ///
    /// # Errors
    /// [`Refused`], with nothing of the text kept.
    pub fn text(&self) -> Result<&str, Refused> {
        self.0.as_deref().map_err(|refused| *refused)
    }
}

impl Drop for Paste {
    fn drop(&mut self) {
        if let Ok(text) = &self.0 {
            HELD.fetch_sub(text.len(), Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
#[path = "paste_tests.rs"]
mod tests;
