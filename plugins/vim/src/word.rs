//! `w`, `b` and `e` as Vim's search.c has them: three classes of
//! char, a line's end counting as a blank, an empty line as a word.

use crate::{Effect, Mode, Vim, operator::Motion};

/// Blank, keyword or other; a line's end and the text's end are blank.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Class {
    Blank,
    Keyword,
    Other,
}

/// Whether two chars are of one class, for the word objects.
pub fn same_class(big: bool, a: Option<char>, b: Option<char>) -> bool {
    class(a, big) == class(b, big)
}

fn class(c: Option<char>, big: bool) -> Class {
    match c {
        None | Some(' ' | '\t' | '\n') => Class::Blank,
        Some(c) if c.is_alphanumeric() || c == '_' || c as u32 > 191 => {
            Class::Keyword
        }
        Some(_) if big => Class::Keyword,
        Some(_) => Class::Other,
    }
}

impl Vim {
    fn class_at(&self, at: usize, big: bool) -> Class {
        class(self.char_at(at), big)
    }

    /// `at` is an empty line: on a `\n` that starts its line.
    pub(crate) fn empty_line(&self, at: usize) -> bool {
        self.buffer_state.text[at..].starts_with('\n')
            && self.line_start(at) == at
    }

    /// Forward over chars of `class` from `at`; blanks stop at an
    /// empty line, since that is a word.
    fn skip(&self, mut at: usize, class: Class, big: bool) -> usize {
        let word = |at| class == Class::Blank && self.empty_line(at);
        let len = self.buffer_state.text.len();
        while at < len && self.class_at(at, big) == class && !word(at) {
            at = self.forward_char(at);
        }
        at
    }

    /// Forward over blanks, empty lines included.
    fn skip_blanks(&self, mut at: usize, big: bool) -> usize {
        while at < self.buffer_state.text.len()
            && self.class_at(at, big) == Class::Blank
        {
            at = self.forward_char(at);
        }
        at
    }

    /// Backward over chars of `class` before `at`.
    fn skip_back(&self, mut at: usize, class: Class, big: bool) -> usize {
        while at > 0 && self.class_at(self.prev_char(at), big) == class {
            at = self.prev_char(at);
        }
        at
    }

    /// Backward over blanks from `at`, stopping on an empty line or
    /// at the start.
    fn back_over_blanks(&self, mut at: usize, big: bool) -> usize {
        let blank = |at| self.class_at(at, big) == Class::Blank;
        while at > 0 && blank(at) && !self.empty_line(at) {
            at = self.prev_char(at);
        }
        at
    }

    /// The word `motion`, `n` times. One that runs out of words goes as
    /// far as it can. Whether all `n` were there.
    pub(crate) fn words(&mut self, motion: Motion, n: usize) -> bool {
        let step = |vim: &mut Self| match motion {
            Motion::WordForward { big } => vim.word_forward(big),
            Motion::WordBack { big } => vim.word_back(big),
            Motion::WordEnd { big } => vim.word_end(big),
            Motion::WordEndBack { big } => vim.word_end_back(big),
            _ => Effect::Nothing,
        };
        let done = (0..n).take_while(|_| step(self) == Effect::Moved).count();
        if done == n || (done > 0 && self.pending.running) {
            return done == n;
        }
        let forward = matches!(
            motion,
            Motion::WordForward { .. } | Motion::WordEnd { .. }
        );
        // As nvim, an operator takes what is ahead, be it nothing.
        let taken = forward && self.pending.running;
        if !taken && (done == 0 || self.word_refused(motion)) {
            self.ring();
        }
        match self.mode {
            _ if !forward || self.pending.running => {}
            Mode::Visual(_) => self.window.cursor = self.bound(),
            _ => {
                self.go_clamped(self.bound());
            }
        }
        false
    }

    /// Whether `motion`, short of its count, rings. As nvim's, a step
    /// that runs off the text is the last one and quiet; only one that
    /// starts at the text's first or last place is refused. An `e` that
    /// finds no word is refused wherever it starts.
    fn word_refused(&self, motion: Motion) -> bool {
        let end = self.prev_char(self.bound());
        match motion {
            Motion::WordForward { big } => {
                self.empty_line(self.bound())
                    || self.class_at(end, big) != Class::Blank
                        && self.class_changes(self.prev_char(end), end, big)
            }
            Motion::WordBack { .. } => self.empty_line(0),
            Motion::WordEndBack { big } => {
                self.empty_line(0)
                    || self.class_at(0, big) != Class::Blank
                        && self.class_changes(0, self.forward_char(0), big)
            }
            _ => true,
        }
    }

    /// `w`: the start of the next word, an empty line counting as one.
    pub(crate) fn word_forward(&mut self, big: bool) -> Effect {
        self.leave_fold(true);
        if self.window.cursor >= self.buffer_state.text.len() {
            return Effect::Nothing;
        }
        let start = self.class_at(self.window.cursor, big);
        let mut at = self.forward_char(self.window.cursor);
        if start != Class::Blank {
            at = self.skip(at, start, big);
        }
        let to = self.skip(at, Class::Blank, big).min(self.bound());
        if !matches!(self.mode, Mode::Visual(_)) {
            return self.go_clamped(to);
        }
        // The end of the text is a place too, but no word to go to from
        // its last char, unless it is an empty line.
        if self.forward_char(self.window.cursor) == self.bound()
            && !self.empty_line(self.bound())
        {
            return Effect::Nothing;
        }
        self.go(to)
    }

    /// `w` for the last count under an operator: stops at the end of
    /// the line it is on rather than crossing it, but for an empty one,
    /// and at the text's end.
    pub(crate) fn word_forward_op(&mut self, big: bool) -> Effect {
        self.leave_fold(true);
        if self.window.cursor >= self.buffer_state.text.len() {
            return Effect::Nothing;
        }
        let end = self.line_end(self.window.cursor);
        let start = self.class_at(self.window.cursor, big);
        let mut at = self.forward_char(self.window.cursor);
        if self.empty_line(end) && end < self.bound() {
            return self.go(at);
        }
        if start != Class::Blank {
            at = self.skip(at, start, big);
        }
        at = self.skip(at, Class::Blank, big);
        self.go(at.min(end))
    }

    /// Whether the char at `next` is of another class than the one at
    /// `at`: `at` is a word's last char.
    pub(crate) fn class_changes(
        &self,
        at: usize,
        next: usize,
        big: bool,
    ) -> bool {
        self.class_at(at, big) != self.class_at(next, big)
    }

    /// The cursor is on a blank.
    pub(crate) fn on_blank(&self) -> bool {
        self.class_at(self.window.cursor, false) == Class::Blank
    }

    /// `e`: the end of the word, or of the next one when on an end.
    pub(crate) fn word_end(&mut self, big: bool) -> Effect {
        self.leave_fold(true);
        if self.window.cursor >= self.buffer_state.text.len() {
            return Effect::Nothing;
        }
        let start = self.class_at(self.window.cursor, big);
        let mut at = self.forward_char(self.window.cursor);
        let next = start == Class::Blank || self.class_at(at, big) != start;
        if next {
            at = self.skip_blanks(at, big);
        }
        if next && at >= self.bound() && !self.pending.running {
            return Effect::Nothing;
        }
        at = self.skip(at, self.class_at(at, big), big);
        self.go_clamped(self.prev_char(at))
    }

    /// `b`: the start of the word before, an empty line counting as
    /// one.
    pub(crate) fn word_back(&mut self, big: bool) -> Effect {
        self.leave_fold(false);
        if self.window.cursor == 0 {
            return Effect::Nothing;
        }
        let start = self.class_at(self.window.cursor, big);
        let mut at = self.prev_char(self.window.cursor);
        if start == Class::Blank || self.class_at(at, big) != start {
            at = self.back_over_blanks(at, big);
        }
        let word = self.class_at(at, big);
        if word == Class::Blank {
            return self.go(at);
        }
        self.go(self.skip_back(at, word, big))
    }
    /// Back to the previous word end, retaining empty lines as stops.
    pub(crate) fn word_end_back(&mut self, big: bool) -> Effect {
        if self.window.cursor == 0 {
            return Effect::Nothing;
        }
        let word = self.class_at(self.window.cursor, big);
        let mut at = self.prev_char(self.window.cursor);
        if word != Class::Blank && self.class_at(at, big) == word {
            at = self.skip_back(at, word, big);
            at = self.prev_char(at);
        }
        at = self.back_over_blanks(at, big);
        self.go(at)
    }
}
