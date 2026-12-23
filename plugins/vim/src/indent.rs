//! The indent copied onto a new line, pending until something is typed.

use alloc::string::String;

use crate::{Effect, Vim};

impl Vim {
    /// A new line after the cursor with `indent` copied onto it, as
    /// `autoindent` does; an indent still pending on the old line goes
    /// with the same edit, so that line is left empty.
    pub(crate) fn open_line(&mut self, indent: &str) -> Effect {
        let pending = self.pending_indent();
        let at = self.window.cursor - pending;
        let text = alloc::format!("\n{indent}");
        self.window.cursor = at + text.len();
        self.indent = indent.len();
        self.edit(at, pending, text)
    }

    /// The bytes of indent copied onto the cursor's line, no longer
    /// pending. None once the text or the cursor has changed without a
    /// key: the bytes before the cursor are then not that indent.
    fn pending_indent(&mut self) -> usize {
        let pending = core::mem::take(&mut self.indent);
        let start = self.line_start(self.window.cursor);
        let before = &self.buffer_state.text[start..self.window.cursor];
        let copied = before.len() == pending
            && before.chars().all(|c| matches!(c, ' ' | '\t'));
        if copied { pending } else { 0 }
    }

    /// The indent nothing was typed after, removed; the cursor at
    /// the line's start. Text right after it keeps it, as in Neovim.
    pub(crate) fn drop_indent(&mut self) -> Option<Effect> {
        let pending = self.pending_indent();
        let next = self.char_at(self.window.cursor);
        if pending == 0 || !matches!(next, None | Some('\n' | ' ' | '\t')) {
            return None;
        }
        let at = self.window.cursor - pending;
        self.window.cursor = at;
        Some(self.edit(at, pending, String::new()))
    }

    /// The same for a cursor that left the indent at `from` for another
    /// line, where it stays.
    pub(crate) fn indent_left(&mut self, from: usize) -> Option<Effect> {
        let to = self.window.cursor;
        if self.line_start(to) == self.line_start(from) {
            return None;
        }
        let len = self.buffer_state.text.len();
        self.window.cursor = from;
        let dropped = self.drop_indent();
        let gone = len - self.buffer_state.text.len();
        self.window.cursor = if to > from { to - gone } else { to };
        dropped
    }

    pub(crate) fn home(&mut self) -> Effect {
        self.go(self.line_start(self.window.cursor));
        Effect::Moved
    }

    /// `<Up>` and `<Down>` after it stay at the line ends, but as in
    /// Neovim not in an insert that repeats.
    pub(crate) fn end(&mut self) -> Effect {
        self.go(self.line_end(self.window.cursor));
        if !self.will_repeat() {
            (self.window.want, self.keep_want) = (usize::MAX, true);
        }
        Effect::Moved
    }
}
