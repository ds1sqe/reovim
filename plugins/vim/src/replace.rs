//! Replace-mode restoration belongs to the current typing session.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Effect, Mode, Vim};

#[derive(Debug, Default)]
pub struct Replacing {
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
}

impl Vim {
    pub(super) fn enter_replace(&mut self) -> Effect {
        self.enter_insert();
        self.mode = Mode::Replace;
        self.replacing.clear();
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
            self.replacing.clear();
            return effect;
        };
        self.window.cursor = old.at;
        self.edit(old.at, old.inserted, old.text)
    }
}
