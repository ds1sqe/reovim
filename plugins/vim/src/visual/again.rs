//! `3V`: a count before the key that starts a selection.

use super::Visual;
use crate::macros::Made;
use crate::{Effect, Key, Mode, Vim, operator::Motion};

/// The size of the text the last operator on a selection took.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub(super) kind: Visual,
    lines: usize,
    /// Screen cells; of a charwise selection over more lines, the
    /// cell it ends at.
    cells: usize,
}

impl Vim {
    /// The selection is an operator's now: left, and its size kept for
    /// a count before the next one. As nvim, `1v` stands for the keys
    /// that selected it when they would not select as much again.
    pub(crate) fn take_visual(&mut self) {
        let Mode::Visual(kind) = self.mode else { return };
        let (lo, hi) = self.ends();
        let ((first, a), (last, b)) = (self.corner(lo), self.corner(hi));
        let cells = if self.window.to_end || self.window.want == usize::MAX {
            usize::MAX
        } else if kind == Visual::Char && first < last {
            b.end - 1
        } else {
            a.end.max(b.end) - a.start.min(b.start)
        };
        let lines = last - first + 1;
        self.repeat.size = Some(Size { kind, lines, cells });
        if self.repeat.made != Made::Keys {
            self.reselected_by("1v");
        }
        self.undo_to_selection();
        self.leave_visual();
    }

    /// An undo goes back to where the selection was started.
    pub(crate) fn undo_to_selection(&mut self) {
        let origin = self.byte_at(self.window.visual_origin);
        self.buffer_state.undone.saved = Some(self.position_of(origin));
        self.buffer_state.undone.want =
            self.cells(self.line_start(origin), origin);
    }

    /// `keys` in the record for the ones that made the selection. The
    /// register named for the operator stays with it.
    pub(crate) fn reselected_by(&mut self, keys: &str) {
        if self.repeat.replaying {
            return;
        }
        let named = self.repeat.register.map(|name| ['"', name]);
        let keys = keys.chars().chain(named.into_iter().flatten());
        let made = self.repeat.selected.min(self.repeat.record.len());
        self.repeat.record.splice(..made, keys.map(Key::Char));
    }

    /// A scroll or the wheel took the cursor from `from`. It has moved
    /// when the eye sees it elsewhere: `$` leaves it on the line's end,
    /// and a scroll puts it on the last char there.
    pub(crate) fn scrolled_from(&mut self, from: usize) {
        let seen = |at| match self.line_end(at) {
            end if end == at => self.last_char(at),
            _ => at,
        };
        if seen(from) != seen(self.window.cursor) {
            self.repeat.made = Made::Scroll;
        }
    }

    /// The wheel puts the cursor at `to`. A search line that is open
    /// puts it back.
    pub(crate) fn wheeled(&mut self, to: usize) -> Effect {
        let from = self.window.cursor;
        let effect = self.go(to);
        if self.preview.is_none() {
            self.scrolled_from(from);
        }
        effect
    }

    /// `v`, `V` or Ctrl-V in normal mode. As nvim, a count takes that
    /// many times what the last operator took, in its own kind, or that
    /// many chars or lines when there was none.
    pub(crate) fn start_counted(&mut self, kind: Visual, n: usize) -> Effect {
        let effect = self.enter_visual(kind);
        if n == 0 {
            return effect;
        }
        match self.repeat.size {
            Some(size) => self.select_size(size, n),
            None if n == 1 => {}
            None => {
                let motion = match kind {
                    Visual::Line => Motion::Down,
                    _ => Motion::Right,
                };
                self.keep_want = false;
                // As nvim, a start that was refused is not typed again.
                self.repeat.made = match self.move_by(motion, n - 1) {
                    Effect::Nothing => Made::Scroll,
                    _ => Made::Keys,
                };
            }
        }
        effect
    }

    /// `size`, `n` times over, from the cursor on.
    fn select_size(&mut self, size: Size, n: usize) {
        self.mode = Mode::Visual(size.kind);
        let mut place = self.pos_at(self.window.cursor);
        if size.kind != Visual::Char || size.lines > 1 {
            place.line = place
                .line
                .saturating_add(size.lines.saturating_mul(n) - 1)
                .min(self.line_count() - 1);
        }
        let want = match size.kind {
            _ if size.cells == usize::MAX => usize::MAX,
            Visual::Char if size.lines > 1 => size.cells,
            // Whole lines keep the cursor's own column.
            Visual::Line => {
                self.window.cursor = self.byte_at(place);
                self.window.want = self.wanted();
                return;
            }
            _ => self.wanted().saturating_add(size.cells.saturating_mul(n) - 1),
        };
        let start = self.line_at(place.line).unwrap_or(0);
        self.window.cursor = self.at_screen_column(start, want);
        self.window.want = if want == usize::MAX || size.kind == Visual::Block {
            want
        } else {
            self.wanted()
        };
    }
}
