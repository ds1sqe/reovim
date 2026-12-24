//! The indent copied onto a new line, pending until something is typed.

use alloc::string::String;

use crate::{Effect, Mode, Vim};

impl Vim {
    /// A new line after the cursor with `indent` copied onto it, as
    /// `autoindent` does, in place of the blanks there; an indent still
    /// pending on the old line goes with the same edit, so that line is
    /// left empty.
    pub(crate) fn open_line(&mut self, indent: &str) -> Effect {
        let pending = self.pending_indent().unwrap_or(0);
        let cursor = self.window.cursor;
        let at = cursor - pending;
        let blanks = self.buffer_state.text[cursor..]
            .bytes()
            .take_while(|c| matches!(c, b' ' | b'\t'))
            .count();
        let over = &self.buffer_state.text[cursor..cursor + blanks];
        let over = String::from(over);
        let text = alloc::format!("\n{indent}");
        self.window.cursor = at + text.len();
        self.indent = Some(indent.len());
        let effect = self.edit(at, pending + blanks, text);
        if self.mode == Mode::Replace {
            self.replacing.opened(at, over, indent.len());
        }
        effect
    }

    /// The bytes of indent copied onto the cursor's line, no longer
    /// pending. None once the text or the cursor has changed without a
    /// key: the bytes before the cursor are then not that indent.
    fn pending_indent(&mut self) -> Option<usize> {
        let pending = self.indent.take()?;
        let start = self.line_start(self.window.cursor);
        let before = &self.buffer_state.text[start..self.window.cursor];
        let copied = before.len() == pending
            && before.chars().all(|c| matches!(c, ' ' | '\t'));
        copied.then_some(pending)
    }

    /// The indent nothing was typed after, removed; the cursor at
    /// the line's start. Text right after it keeps it, as in Neovim.
    pub(crate) fn drop_indent(&mut self) -> Option<Effect> {
        let pending = self.pending_indent()?;
        let cursor = self.window.cursor;
        // They are ahead where whole lines were put before them.
        let rest = &self.buffer_state.text[cursor..self.line_end(cursor)];
        let blanks = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let before = if blanks == rest.len() { pending } else { 0 };
        if before + blanks == 0 {
            return None;
        }
        self.window.cursor = cursor - before;
        Some(self.edit(cursor - before, before + blanks, String::new()))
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
