//! A text whose bytes are not UTF-8: it is shown and never edited.
//!
//! Each bad byte is shown as U+FFFD, which has three bytes, so a place
//! in the shown text is another place in the file.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::operator::Took;
use crate::{Effect, Mode, Register, Vim, effect_edits};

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

    /// Take back the edits `effect` made in a text that is not UTF-8,
    /// before a mark, the undo list or the host sees one of them.
    /// `before` and `typed` are [`Vim::changing`]'s.
    pub(crate) fn takes_back(
        &mut self,
        (line, column): (usize, usize),
        effect: &mut Effect,
        typed: bool,
    ) -> bool {
        let Some(raw) = &self.buffer_state.raw else { return false };
        if effect_edits(effect).is_empty() {
            return false;
        }
        self.buffer_state.text = String::from_utf8_lossy(raw).into_owned();
        self.buffer_state.undone.saved = None;
        self.buffer_state.undone.put = None;
        self.window.cursor =
            self.at_column(self.line_at(line).unwrap_or(0), column);
        self.window.block = None;
        self.indent = 0;
        self.joining = false;
        if !typed {
            self.mode = Mode::Normal;
            self.clamp();
        }
        *effect = self.error(NOT_UTF8);
        true
    }

    /// The change under way is what `.` repeats, unless it is refused.
    pub(crate) fn repeats(&mut self) {
        let record = core::mem::take(&mut self.repeat.record);
        if self.is_utf8() {
            self.repeat.last = record;
        }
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
