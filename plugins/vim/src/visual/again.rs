//! `3V`: a count before the key that starts a selection.

use super::Visual;
use crate::{Effect, Mode, Vim, operator::Motion};

/// The size of the text the last operator on a selection took.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    kind: Visual,
    lines: usize,
    /// Screen cells; of a charwise selection over more lines, the
    /// cell it ends at.
    cells: usize,
}

impl Vim {
    /// The selection is an operator's now: left, and its size kept for
    /// a count before the next one.
    pub(crate) fn take_visual(&mut self) {
        let Mode::Visual(kind) = self.mode else { return };
        let (lo, hi) = self.ends();
        let ((first, a), (last, b)) = (self.corner(lo), self.corner(hi));
        let cells = if self.window.want == usize::MAX {
            usize::MAX
        } else if kind == Visual::Char && first < last {
            b.end - 1
        } else {
            a.end.max(b.end) - a.start.min(b.start)
        };
        let lines = last - first + 1;
        self.repeat.size = Some(Size { kind, lines, cells });
        self.leave_visual();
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
            None if kind == Visual::Line => {
                self.move_by(Motion::Down, n - 1);
            }
            None => {
                self.move_by(Motion::Right, n - 1);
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
