//! A text that is shown and never edited: one whose bytes are not UTF-8,
//! or a line that stands for a file too large to be shown.
//!
//! Each bad byte is shown as U+FFFD, which has three bytes, so a place
//! in the shown text is another place in the file.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::operator::Took;
use crate::{Register, Vim};

/// Why an edit of such a text is refused, and what does edit it.
///
/// ```
/// use reovim_plugin_vim::{NOT_UTF8, Vim};
/// let mut vim = Vim::default();
/// vim.loaded(b"\xba1");
/// vim.ran(|vim| vim.replace(0, 3, "Y".into()));
/// assert_eq!(vim.saying(), NOT_UTF8);
/// assert_eq!(vim.text(), "\u{fffd}1");
/// ```
pub const NOT_UTF8: &str = "not UTF-8: :mount hex edits its bytes";

/// Why an edit is refused where the text is not the file's.
///
/// ```
/// use reovim_client_api::{Key, NONE, keyboard::Press, mode, origin};
/// use reovim_plugin_vim::{E21, Vim, keyed};
/// let mut vim = Vim::default();
/// vim.loaded(b"9 bytes\n");
/// vim.modifiable(false);
/// let press = Press { key: 0, when: 0, source: NONE };
/// vim.key(keyed(Key::Char('i'), origin::TYPED, &press));
/// assert_eq!((vim.saying(), vim.state().mode), (E21.into(), mode::NORMAL));
/// ```
pub const E21: &str = "E21: Cannot make changes, 'modifiable' is off";

/// The text shown for `bytes`, and `bytes` where that text is not them.
pub fn shown(bytes: &[u8]) -> (Cow<'_, str>, Option<Vec<u8>>) {
    let text = String::from_utf8_lossy(bytes);
    let raw = matches!(text, Cow::Owned(_)).then(|| bytes.to_vec());
    (text, raw)
}

impl Vim {
    /// Whether the keys that follow may edit the text. Where they may
    /// not, no Insert or Replace mode begins either.
    pub const fn modifiable(&mut self, on: bool) {
        self.fixed = !on;
    }

    /// Why every edit is refused: the text is not the Buffer's own bytes.
    /// A U+FFFD the file itself holds is text like any other.
    pub(crate) const fn uneditable(&self) -> Option<&'static str> {
        if self.buffer_state.raw.is_some() {
            return Some(NOT_UTF8);
        }
        if self.fixed { Some(E21) } else { None }
    }

    /// Whether a register takes `taken`: not from a delete that is about
    /// to be refused. A yank says when U+FFFD is not what the file has.
    pub(crate) fn takes(&mut self, taken: &Register, took: Took) -> bool {
        if self.uneditable().is_none() {
            return true;
        }
        let raw = self.buffer_state.raw.is_some();
        if raw && matches!(took, Took::Yank) && taken.text.contains('\u{fffd}')
        {
            self.say(String::from("not UTF-8: yanked with \u{fffd} in it"));
        }
        matches!(took, Took::Yank)
    }
}
