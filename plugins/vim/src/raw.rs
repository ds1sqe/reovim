//! A text whose bytes are not UTF-8: it is shown and never edited.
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

/// The text shown for `bytes`, and `bytes` where that text is not them.
pub fn shown(bytes: &[u8]) -> (Cow<'_, str>, Option<Vec<u8>>) {
    let text = String::from_utf8_lossy(bytes);
    let raw = matches!(text, Cow::Owned(_)).then(|| bytes.to_vec());
    (text, raw)
}

impl Vim {
    /// Whether the text is the Buffer's own bytes, which every edit
    /// needs. A U+FFFD the file itself holds is text like any other.
    pub(crate) const fn is_utf8(&self) -> bool {
        self.buffer_state.raw.is_none()
    }

    /// Whether a register takes `taken`: not from a delete that is about
    /// to be refused. A yank says when U+FFFD is not what the file has.
    pub(crate) fn takes(&mut self, taken: &Register, took: Took) -> bool {
        if self.is_utf8() {
            return true;
        }
        if matches!(took, Took::Yank) && taken.text.contains('\u{fffd}') {
            self.say(String::from("not UTF-8: yanked with \u{fffd} in it"));
        }
        matches!(took, Took::Yank)
    }
}
