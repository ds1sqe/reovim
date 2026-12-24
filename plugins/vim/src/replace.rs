//! What Replace mode typed over, for `<BS>` to bring back.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Effect, Mode, Vim, collect};

#[derive(Debug, Default)]
pub struct Replacing {
    /// From the first byte to the last, all before the last change of the
    /// text: `changed` ends the others.
    overwritten: Vec<Overwritten>,
}

#[derive(Debug)]
struct Overwritten {
    at: usize,
    inserted: usize,
    text: String,
}

impl Replacing {
    pub fn clear(&mut self) {
        self.overwritten.clear();
    }

    /// The text changed from `at` on, and what was typed over there is not
    /// where it was. Every change of the text says so; one that knows
    /// better notes it after.
    pub fn changed(&mut self, at: usize) {
        let before = |one: &Overwritten| one.at + one.inserted <= at;
        self.overwritten.truncate(self.overwritten.partition_point(before));
    }

    /// The indent of the line at `line` was `old` bytes and is `new` now.
    /// `<BS>` goes back into it from the text, so its end stays the same.
    pub fn shifted(&mut self, line: usize, old: usize, new: usize) {
        let gone = |at| at >= line && at + new < line + old;
        self.overwritten.retain(|one| !gone(one.at));
        for one in self.overwritten.iter_mut().filter(|one| one.at >= line) {
            one.at = one.at + new - old;
        }
    }

    /// A line was begun at `at`, in place of the blanks `text`, with
    /// `indent` bytes copied onto it.
    pub fn opened(&mut self, at: usize, text: String, indent: usize) {
        self.overwritten.push(Overwritten { at, inserted: 1, text });
        self.added(at + 1..at + 1 + indent);
    }

    /// The indent of the line at `line` ends at `to`, where the cursor
    /// is, and ended at `from`. What the bytes gone were typed over comes
    /// back with the last one left.
    pub fn widened(&mut self, line: usize, from: usize, to: usize) {
        let left = self.overwritten.partition_point(|one| one.at < to);
        let gone = self.overwritten.drain(left..).map(|one| one.text);
        let text: String = gone.collect();
        if to > line && !text.is_empty() {
            match self.overwritten.last_mut() {
                Some(last) if last.at + 1 == to => last.text += &text,
                _ => self.overwritten.push(Overwritten {
                    at: to - 1,
                    inserted: 1,
                    text,
                }),
            }
        }
        self.added(from..to);
    }

    /// Bytes typed over nothing.
    fn added(&mut self, bytes: core::ops::Range<usize>) {
        let nothing = |at| Overwritten { at, inserted: 1, text: String::new() };
        self.overwritten.extend(bytes.map(nothing));
    }

    /// Text was put, not typed, before the cursor, which is where `before`
    /// ends. As nvim, `<BS>` brings back what was typed over all the same,
    /// in place of the last characters there.
    pub fn carried(&mut self, before: &str) {
        let covered = core::mem::take(&mut self.overwritten);
        let last = before.char_indices().rev();
        let places = last.zip(covered.into_iter().rev());
        self.overwritten = places
            .map(|((at, c), Overwritten { text, .. })| Overwritten {
                at,
                inserted: c.len_utf8(),
                text,
            })
            .collect();
        self.overwritten.reverse();
    }
}

impl Vim {
    pub(super) fn enter_replace(&mut self) -> Effect {
        self.enter_insert();
        self.mode = Mode::Replace;
        self.replacing.clear();
        Effect::Moved
    }

    pub(super) fn overtyped(&mut self, c: char) -> Effect {
        self.indent = None;
        let at = self.window.cursor;
        let end = self.forward_char(at).min(self.line_end(at));
        let text = String::from(&self.buffer_state.text[at..end]);
        let inserted = c.len_utf8();
        self.window.cursor += inserted;
        let effect = self.edit(at, end - at, String::from(c));
        self.replacing.overwritten.push(Overwritten { at, inserted, text });
        effect
    }

    /// Back to `from`, what was there put back, and `spaces` typed.
    pub(super) fn restore_back(
        &mut self,
        from: usize,
        spaces: usize,
    ) -> Effect {
        let taken = &self.buffer_state.text[from..self.window.cursor];
        let mut edits = Vec::new();
        for _ in 0..taken.chars().count() {
            let effect = self.replace_backspace();
            collect(&mut edits, effect);
        }
        if spaces > 0 {
            let at = self.window.cursor;
            self.window.cursor += spaces;
            let effect = self.edit(at, 0, " ".repeat(spaces));
            self.replacing.added(at..at + spaces);
            collect(&mut edits, effect);
        }
        let edits = self.as_one(&edits);
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    fn replace_backspace(&mut self) -> Effect {
        let old = self.replacing.overwritten.pop();
        let Some(old) =
            old.filter(|old| old.at + old.inserted == self.window.cursor)
        else {
            self.window.cursor = self.prev_char(self.window.cursor);
            self.replacing.clear();
            return Effect::Moved;
        };
        self.window.cursor = old.at;
        self.edit(old.at, old.inserted, old.text)
    }
}
