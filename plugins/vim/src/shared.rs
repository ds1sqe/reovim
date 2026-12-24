//! The second keys that do the same in Normal mode and in a selection:
//! both ask here, so one that is added is in both.

use crate::{Effect, Key, Mode, Vim, Visual, tab_command::TabCommand};

/// Whether a bound `line` only moves the cursor.
pub fn moves(line: &str) -> bool {
    let name = line.split_whitespace().next();
    let hunk = matches!(name, Some("GitNextHunk" | "GitPreviousHunk"));
    hunk || matches!(name, Some("DiagnosticNext" | "DiagnosticPrevious"))
}

impl Vim {
    /// `key` after `first`, or `None` when it is not one of these.
    pub(crate) fn shared_second(
        &mut self,
        first: char,
        key: Key,
        count: usize,
    ) -> Option<Effect> {
        let Key::Char(c) = key else { return None };
        let effect = match (first, c) {
            ('z', _) => return self.view_command(c, count),
            (']', 'h') if self.pending.operator.is_none() => {
                self.ex(&alloc::format!("GitNextHunk {}", count.max(1)))
            }
            ('[', 'h') if self.pending.operator.is_none() => {
                self.ex(&alloc::format!("GitPreviousHunk {}", count.max(1)))
            }
            // As nvim, no name goes over a line's end.
            ('g', 'F') if self.selects_lines() => return Some(self.unknown()),
            ('g', 'F') => Effect::FileAtCursor,
            ('g', 'd') => Effect::GoToPosition,
            ('g', 't' | 'T') => {
                self.pending.operator = None;
                Effect::Tab(TabCommand::Cycle { backward: c == 'T', count })
            }
            _ => return None,
        };
        // None of it is what `.` types again.
        self.unrecorded();
        Some(effect)
    }

    /// `key`, `I` or `A`, over a selection, `n` times. As nvim, `.` does
    /// not take the count again.
    pub(crate) fn visual_insert(
        &mut self,
        kind: Visual,
        key: Key,
        n: usize,
    ) -> Effect {
        if !self.repeat.replaying {
            self.repeat.record.truncate(self.repeat.selected);
            self.repeat.record.push(key);
        }
        let append = key == Key::Char('A');
        let effect = if kind == Visual::Block {
            self.block_insert(append)
        } else {
            self.insert_beside(append)
        };
        self.count_insert(key, n);
        effect
    }

    /// `I` and `A` over chars or lines. As nvim, both take the line that
    /// the selection was started on from its first column, so `I` inserts
    /// there unless the cursor is on a line above it, and `A` after the
    /// cursor, but at a line's first column before it.
    fn insert_beside(&mut self, append: bool) -> Effect {
        let to_end = self.window.want == usize::MAX;
        let from = self.line_start(self.window.anchor);
        let cursor = self.window.cursor;
        let at = if append { from.max(cursor) } else { from.min(cursor) };
        let at = if !append || at == self.line_start(at) {
            at
        } else if to_end {
            // As nvim, `$` leaves it before the last char.
            self.last_char(at)
        } else {
            self.forward_char(at).min(self.line_end(at))
        };
        self.take_visual();
        if let Some(size) = &mut self.repeat.size {
            // As nvim, `.` and `1v` take whole lines after either.
            size.kind = Visual::Line;
        }
        self.window.cursor = at;
        self.enter_insert()
    }

    /// The selection given up by a command that does not use it.
    ///
    /// ```
    /// use reovim_client_api::{NONE, keyboard::Press, origin};
    /// use reovim_plugin_vim::{Key, Mode, Vim, keyed};
    /// let mut vim = Vim::default();
    /// let none = Press { key: 0, when: 0, source: NONE };
    /// vim.key(keyed(Key::Char('v'), origin::TYPED, &none));
    /// vim.deselect();
    /// assert_eq!(vim.mode(), Mode::Normal);
    /// ```
    pub fn deselect(&mut self) {
        if matches!(self.mode, Mode::Visual(_)) {
            self.leave_visual();
        }
    }
}
