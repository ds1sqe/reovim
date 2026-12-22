//! Indent at the left edge of each selected row.

use core::ops::Range;

use crate::operator::whitespace;

use super::{Effect, Operator, Row, String, Vim, edge};

impl Vim {
    pub(super) fn block_shifted(
        &mut self,
        rows: &[Row],
        left: usize,
        op: Operator,
        times: usize,
    ) -> Effect {
        let cells = self.shiftwidth().saturating_mul(times);
        let shift = if op == Operator::ShiftRight {
            Self::block_right
        } else {
            Self::block_left
        };
        let effect = self.block_edits(rows, |vim, row| {
            (row.left.cell == left && row.right.through > row.start)
                .then(|| shift(vim, row, cells))
        });
        let at = rows[0].left.at.min(self.line_end(rows[0].start));
        self.window.cursor = self.buffer_state.text.floor_char_boundary(at);
        self.clamp();
        self.joining = false;
        effect
    }

    fn block_right(&self, row: &Row, cells: usize) -> (Range<usize>, String) {
        let edge = row.left;
        let text = &self.buffer_state.text;
        let prefix = &text[row.start..edge.at];
        let blank = prefix.trim_end_matches([' ', '\t']);
        let start = row.start + blank.len();
        let from = self.block_cells(blank);
        if edge.before > 0 && self.char_at(edge.at) != Some('\t') {
            // A shift inside a wide character inserts a full indent
            // before it, keeping the character intact.
            return (edge.at..edge.at, whitespace(0, cells, self.tabstop()));
        }
        let rest = text[edge.at..].trim_start_matches([' ', '\t']);
        let end = text.len() - rest.len();
        let to = self.block_cells(&text[row.start..end]) + cells;
        (start..end, whitespace(from, to, self.tabstop()))
    }

    fn block_left(&self, row: &Row, cells: usize) -> (Range<usize>, String) {
        let left = row.left;
        let text = &self.buffer_state.text;
        let rest = text[left.through..].trim_start_matches([' ', '\t']);
        let end = text.len() - rest.len();
        let to = self.block_cells(&text[row.start..end]);
        let target = to.saturating_sub(cells).max(left.cell);
        // Keep the blanks before the target as they are, and only the
        // part of a tab crossing it as spaces.
        let kept = edge(self, left.at, left.cell - left.before, target);
        (kept.at..end, " ".repeat(kept.before))
    }
}
