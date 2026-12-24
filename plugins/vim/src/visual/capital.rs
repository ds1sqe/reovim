//! The commands of a selection that only it has, or that do more there
//! than their Normal mode key: the capitals, `O`, a second key after
//! `g`, and what leaves the selection as it is.

use alloc::string::String;

use super::Visual;
use crate::operator::{Extent, Motion, Operator};
use crate::{Effect, Key, Kind, Mode, Register, Vim};

impl Vim {
    /// `C`, `D`, `R`, `S`, `X` and `Y`: `c`, `d` or `y` over whole
    /// lines, whatever was selected. In a block `C` and `D` reach every
    /// line's end, and `X` and `Y` are `x` and `y`.
    pub(super) fn capital(&mut self, kind: Visual, key: char) -> Effect {
        let op = match key {
            'C' | 'R' | 'S' => Operator::Change,
            'Y' => Operator::Yank,
            _ => Operator::Delete,
        };
        // As nvim, `.` selects again and types the lower-case key.
        if let Some(last) = self.repeat.record.last_mut() {
            *last = Key::Char(op.key());
        }
        if kind == Visual::Block && !matches!(key, 'R' | 'S') {
            self.window.to_end |= matches!(key, 'C' | 'D');
            return self.visual_operate(kind, op, 1);
        }
        let (lo, hi) = self.ends();
        let lines = (self.line_start(lo), hi, Extent::Linewise);
        self.take_visual();
        // By its size, too, it is whole lines that `.` takes.
        if let Some(size) = &mut self.repeat.size {
            size.kind = Visual::Line;
        }
        self.apply_visual(op, lines)
    }

    /// `o`, and `O`, which in a block goes to the other corner of the
    /// cursor's own line.
    pub(super) fn swap_ends(&mut self, across: bool) -> Effect {
        let (anchor, cursor) = (self.window.anchor, self.window.cursor);
        if !across {
            (self.window.anchor, self.window.cursor) = (cursor, anchor);
            return Effect::Moved;
        }
        let (a, c) = (self.corner(anchor).1, self.corner(cursor).1);
        let (left, right) = (a.start.min(c.start), a.end.max(c.end) - 1);
        let (a, c) = (self.line_start(anchor), self.line_start(cursor));
        self.window.anchor = self.at_screen_column(a, left);
        self.window.cursor = self.at_screen_column(c, right);
        if self.window.cursor == cursor {
            self.window.anchor = self.at_screen_column(a, right);
            self.window.cursor = self.at_screen_column(c, left);
        }
        Effect::Moved
    }

    /// `g` and `key` in a selection: `gu`, `gU` and `g~` are `u`, `U`
    /// and `~`.
    pub(super) fn visual_g(&mut self, kind: Visual, key: char) -> Effect {
        let op = match key {
            'u' => Operator::Lower,
            'U' => Operator::Upper,
            '~' => Operator::Toggle,
            '?' => Operator::Rot13,
            'J' => return self.visual_join(false),
            _ => return self.reselect(),
        };
        self.visual_operate(kind, op, 1)
    }

    /// `m`, `@` and `q` with the `name` after them: the selection
    /// stays, but for a macro on each of its lines. As nvim, `.` types
    /// what a macro typed, not its name.
    pub(super) fn beside_selection(
        &mut self,
        first: char,
        name: char,
        n: usize,
    ) -> Effect {
        if first == 'm' {
            return self.set_mark(name);
        }
        if first == '@' && self.mode == Mode::Visual(Visual::Line) {
            return self.macro_on_lines(name);
        }
        self.unrecorded();
        let record = core::mem::take(&mut self.repeat.record);
        let effect = if first == '@' {
            self.macro_run(name, n)
        } else {
            self.record_into(name)
        };
        self.repeat.record = record;
        effect
    }

    /// `*` and `#`, as nvim maps them: the selection is left, and what
    /// it held is searched for.
    pub(super) fn star_selected(&mut self, forward: bool, n: usize) -> Effect {
        let Mode::Visual(kind) = self.mode else { return Effect::Nothing };
        let (from, to, _) = self.selection(kind);
        let text = match kind {
            Visual::Char => self.buffer_state.text[from..to].into(),
            Visual::Line => {
                self.buffer_state.text[from..self.line_end(to)].into()
            }
            Visual::Block => self.block_text(),
        };
        // Backwards the first one found is what was selected, unless
        // the cursor stood at its start.
        let block = kind == Visual::Block;
        let start = if block { self.line_start(from) } else { from };
        let own = usize::from(!forward && self.window.cursor != start);
        self.leave_visual();
        if text.is_empty() {
            self.error("E348: No string under cursor");
            return Effect::Nothing;
        }
        self.search.pattern = literal(&text);
        self.search.forward = forward;
        let n = n.saturating_add(own);
        self.motion(Motion::SearchAgain { reversed: false }, n)
    }

    /// `q`: a recording ends, or waits for its name.
    pub(super) fn visual_q(&mut self, count: usize) -> Effect {
        if self.macros.fed {
            return self.unknown();
        }
        if self.macros.recording.is_none() {
            return self.wait('q', count);
        }
        self.unrecorded();
        self.recorded()
    }

    /// Keys that do nothing here are refused, and left out of what `.`
    /// types: a `q` it types waits for no name, and the next key would
    /// run.
    pub(crate) fn unknown(&mut self) -> Effect {
        self.unrecorded();
        self.declined()
    }
}

/// The pattern that matches `text` and nothing else.
fn literal(text: &str) -> String {
    let mut pattern = String::new();
    for c in text.chars() {
        if "\\.*[]^$~\n".contains(c) {
            pattern.push('\\');
        }
        pattern.push(if c == '\n' { 'n' } else { c });
    }
    pattern
}

impl Register {
    /// What is between two copies put over a selection. A block is
    /// repeated where it is put, each row to its width, but over whole
    /// lines it is lines.
    fn between(&self, over: Visual) -> Option<&'static str> {
        match self.kind {
            _ if over == Visual::Line => Some("\n"),
            Kind::Block(_) => None,
            Kind::Line => Some("\n"),
            Kind::Char => Some(""),
        }
    }

    /// The bytes of `n` copies.
    pub(super) fn size(&self, n: usize, over: Visual) -> usize {
        self.between(over).map_or(0, |between| {
            let more = (between.len() + self.text.len()).saturating_mul(n - 1);
            more.saturating_add(self.text.len())
        })
    }

    /// Put `n` times over a selection.
    pub(super) fn times(mut self, n: usize, over: Visual) -> Self {
        let Some(between) = self.between(over) else { return self };
        let more = alloc::format!("{between}{}", self.text).repeat(n - 1);
        self.text.push_str(&more);
        self
    }
}
