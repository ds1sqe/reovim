//! What a terminal pasted: text, whatever bytes it has, and never keys.

use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::insert::Typed;
use crate::operator::Operator;
use crate::visual::Visual;
use crate::{CHANGE, Effect, Key, Mode, Vim, collect};

/// How many texts are kept, and of how many bytes in all.
const TEXTS: usize = 4096;
const BYTES: usize = 8 * CHANGE;

/// The texts pasted, by the number their key carries: what `.` and a
/// macro put in again. The oldest go when there are too many.
#[derive(Debug, Default)]
pub struct Pasted {
    texts: VecDeque<Rc<str>>,
    /// The number of the first of them.
    first: u32,
    bytes: usize,
}

impl Pasted {
    pub fn keep(&mut self, text: &str) -> Key {
        let same = self.texts.iter().position(|kept| **kept == *text);
        let at = same.unwrap_or_else(|| {
            self.bytes += text.len();
            self.texts.push_back(text.into());
            self.texts.len() - 1
        });
        let at = u32::try_from(at).unwrap_or(u32::MAX);
        let number = self.first.wrapping_add(at);
        while (self.texts.len() > TEXTS || self.bytes > BYTES)
            && let Some(oldest) = self.texts.pop_front()
        {
            self.bytes -= oldest.len();
            self.first = self.first.wrapping_add(1);
        }
        Key::Paste(number)
    }

    pub fn text(&self, number: u32) -> Option<Rc<str>> {
        let at = usize::try_from(number.wrapping_sub(self.first)).ok()?;
        self.texts.get(at).cloned()
    }
}

impl Vim {
    /// Keep `text`, which a terminal pasted; the key that puts it in.
    ///
    /// In Insert the text goes in as it is, in Normal as `p` puts it, and
    /// over a selection in its place. No byte of it is a key.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin::TYPED};
    /// use reovim_plugin_vim::{Vim, keyed};
    /// let mut vim = Vim::default();
    /// vim.loaded(b"ab\n");
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// let paste = vim.pasted("x\ndd");
    /// vim.key(keyed(paste, TYPED, &press));
    /// assert_eq!(vim.text(), "ax\nddb\n");
    /// ```
    pub fn pasted(&mut self, text: &str) -> Key {
        self.pasted.keep(text)
    }

    /// The text a [`Key::Paste`] stands for, while it is kept; see
    /// [`Self::pasted`].
    #[must_use]
    pub fn pasted_text(&self, number: u32) -> Option<Rc<str>> {
        self.pasted.text(number)
    }

    /// Whether a command waits for its next key. A paste waits with it,
    /// and goes in where that command leaves the cursor.
    ///
    /// ```
    /// use reovim_client_api::{Key, NONE, keyboard::Press, origin::TYPED};
    /// let mut vim = reovim_plugin_vim::Vim::default();
    /// assert!(!vim.awaits_key());
    /// let press = Press { key: 0, when: 0, source: NONE };
    /// vim.key(reovim_plugin_vim::keyed(Key::Char('d'), TYPED, &press));
    /// assert!(vim.awaits_key());
    /// ```
    #[must_use]
    pub fn awaits_key(&self) -> bool {
        self.pending.count > 0
            || self.pending.key.is_some()
            || self.pending.operator.is_some()
            || self.mode == Mode::Window
    }

    pub(crate) fn put_pasted(&mut self, number: u32) -> Effect {
        let count = core::mem::take(&mut self.pending).count.max(1);
        let Some(text) = self.pasted.text(number) else {
            return self.error("E: the pasted text is no longer kept");
        };
        let effect = match self.mode {
            Mode::Insert if text.is_empty() => return Effect::Nothing,
            Mode::Insert => {
                self.keep(Typed::Pasted(text.clone()));
                return self.pasted_in(&text);
            }
            Mode::Replace => return self.pasted_over(&text),
            Mode::Normal => self.pasted_after(&text, count),
            Mode::Visual(kind) => {
                // The keys that selected are not part of what `.` does.
                self.repeat.record = alloc::vec![Key::Paste(number)];
                self.pasted_selected(kind, &text)
            }
            Mode::Command | Mode::Window => Effect::Nothing,
        };
        self.settle(&effect);
        effect
    }

    /// The text at the cursor, as it is.
    pub(crate) fn pasted_in(&mut self, text: &str) -> Effect {
        self.indent = None;
        self.put_str(text)
    }

    /// The text over as many bytes of the line as its own lines have,
    /// before the cursor's next key, which types over the text again.
    fn pasted_over(&mut self, text: &str) -> Effect {
        if text.is_empty() {
            return Effect::Nothing;
        }
        self.indent = None;
        let at = self.window.cursor;
        let len = text.len() - text.matches('\n').count();
        let mut to = self.line_end(at).min(at + len);
        while !self.buffer_state.text.is_char_boundary(to) {
            to += 1;
        }
        self.edit(at, to - at, text.into())
    }

    fn pasted_after(&mut self, text: &str, count: usize) -> Effect {
        if text.is_empty() {
            return Effect::Nothing;
        }
        if !self.room(text.len().saturating_mul(count), count) {
            return Effect::Moved;
        }
        let put = text.repeat(count);
        self.joining = false;
        self.pasted_at(self.append_at(), &put)
    }

    /// `put` at `at`, the cursor on its last char, or on the line after
    /// when that is a line end.
    fn pasted_at(&mut self, at: usize, put: &str) -> Effect {
        let effect = self.edit(at, 0, put.into());
        self.joining = false;
        let end = at + put.len();
        self.window.cursor =
            if put.ends_with('\n') { end } else { self.prev_char(end) };
        self.clamp();
        effect
    }

    /// The selection deleted as `d` does it, and the text where it was.
    fn pasted_selected(&mut self, kind: Visual, text: &str) -> Effect {
        let (from, to, _) = self.selection(kind);
        let (left, before) = match kind {
            Visual::Block => self.block_from(),
            _ => (from, 0),
        };
        let last = self.line_end(to) >= self.bound();
        let deleted = self.visual_operate(kind, Operator::Delete, 1);
        if text.is_empty() {
            return deleted;
        }
        let mut edits = Vec::new();
        collect(&mut edits, deleted);
        self.joining = !edits.is_empty();
        let mut put = String::from(text);
        let at = match kind {
            Visual::Char => from.min(self.buffer_state.text.len()),
            Visual::Block => (left + before).min(self.line_end(left)),
            // No line follows the ones deleted: the text gets its own.
            Visual::Line if last && !self.buffer_state.text.is_empty() => {
                put.insert(0, '\n');
                self.bound()
            }
            Visual::Line => self.window.cursor,
        };
        collect(&mut edits, self.pasted_at(at, &put));
        Effect::Edits(edits)
    }
}
