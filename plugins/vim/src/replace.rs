//! Replace-mode restoration belongs to the current typing session.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Edit, Effect, Mode, Vim};

#[derive(Debug, Default)]
pub struct Replacing {
    start: usize,
    count: usize,
    overwritten: Vec<Overwritten>,
}

#[derive(Debug)]
struct Overwritten {
    at: usize,
    inserted: usize,
    text: String,
}

fn continued(vim: &mut Vim, text: &str, count: usize) -> Vec<Edit> {
    let mut edits = Vec::new();
    for c in text.chars().cycle().take(text.chars().count() * count) {
        let effect = match c {
            '\n' => vim.open_line(&vim.indent_of(vim.window.cursor)),
            c => vim.overtyped(c),
        };
        if let Effect::Edits(more) = effect {
            edits.extend(more);
        }
    }
    edits
}

impl Vim {
    pub(super) fn enter_replace(&mut self, count: usize) -> Effect {
        if count > crate::macros::BUDGET {
            return self.error("E: Replace count exceeds replay budget");
        }
        self.enter_insert();
        self.mode = Mode::Replace;
        self.replacing = Replacing {
            start: self.window.cursor,
            count,
            overwritten: Vec::new(),
        };
        Effect::Moved
    }

    pub(super) fn overtyped(&mut self, c: char) -> Effect {
        self.indent = 0;
        let at = self.window.cursor;
        let end = self.forward_char(at).min(self.line_end(at));
        let text = String::from(&self.buffer_state.text[at..end]);
        self.replacing.overwritten.push(Overwritten {
            at,
            inserted: c.len_utf8(),
            text,
        });
        self.window.cursor += c.len_utf8();
        self.edit(at, end - at, String::from(c))
    }

    pub(super) fn replace_backspace(&mut self) -> Effect {
        let old = self.replacing.overwritten.pop();
        let Some(old) =
            old.filter(|old| old.at + old.inserted == self.window.cursor)
        else {
            let effect = self.left();
            self.replace_moved();
            return effect;
        };
        self.window.cursor = old.at;
        self.edit(old.at, old.inserted, old.text)
    }

    pub(super) fn replace_moved(&mut self) {
        if self.mode == Mode::Replace {
            self.replacing = Replacing {
                start: self.window.cursor,
                count: 1,
                overwritten: Vec::new(),
            };
        }
    }

    pub(super) fn leave_replace(&mut self) -> Effect {
        let repeat = core::mem::take(&mut self.replacing);
        let text = String::from(
            &self.buffer_state.text[repeat.start..self.window.cursor],
        );
        let work = text.chars().count().checked_mul(repeat.count);
        if work.is_none_or(|n| n > crate::macros::BUDGET) {
            let ending = self.leave_insert();
            self.error("E: Replace count exceeds replay budget");
            return ending;
        }
        let mut edits = continued(self, &text, repeat.count.saturating_sub(1));
        self.replacing = Replacing::default();
        let ending = self.leave_insert();
        if let Effect::Edits(more) = ending {
            edits.extend(more);
        }
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }
}
