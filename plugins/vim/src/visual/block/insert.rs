//! Copy the first line's insertion to the same cell on the other lines.

use crate::edits::spliced;
use crate::limit::Before;

use super::{
    Block, Edge, Effect, Mode, Row, String, Vec, Vim, edge, edited, padded,
};

/// Insert on the first row, then copy the typed text to the others on Esc.
#[derive(Clone, Debug)]
pub struct BlockInsert {
    pub before: Before,
    block: Block,
    append: bool,
    /// Where the cursor goes once text is copied. As nvim, `c` leaves
    /// it on the last char typed.
    cursor: Option<usize>,
    from: usize,
}

impl Vim {
    pub(crate) fn block_insert(&mut self, append: bool) -> Effect {
        let block = self.corners();
        let start = self.line_at(block.first).unwrap_or(0);
        let row = self.block_range(start, block);
        let before = self.before_block(false);
        self.take_visual();
        self.joining = false;
        self.window.cursor = row.left.at;
        // The cursor can only sit after the whole character. Never
        // include a trailing byte of it in the text copied on Esc.
        let from = if append { row.right.through } else { row.left.at };
        let pad = if append && block.right != usize::MAX {
            block.right - row.right.cell
        } else {
            0
        };
        let cursor = Some(row.left.at);
        self.begin_block_insert(before, block, append, cursor, from + pad);
        if pad == 0 {
            return Effect::Moved;
        }
        self.edit(from, 0, " ".repeat(pad))
    }

    pub(super) fn begin_block_insert(
        &mut self,
        before: Before,
        block: Block,
        append: bool,
        cursor: Option<usize>,
        from: usize,
    ) {
        self.window.block =
            Some(BlockInsert { before, block, append, cursor, from });
        self.window.cursor = from;
        self.mode = Mode::Insert;
        self.indent = 0;
    }

    /// The text typed on the first row, copied to the others. `None` when
    /// the cursor is before that text or on another line: then there is
    /// nothing to copy, and the insert ends where it is, as any other.
    pub(crate) fn finish_block(
        &mut self,
        insert: BlockInsert,
    ) -> Option<Effect> {
        let text = &self.buffer_state.text;
        let end = self.window.cursor;
        let typed = text.get(insert.from..end)?;
        if typed.contains('\n') {
            return None;
        }
        self.window.cursor = self.stepped_back();
        let from = self.copied_from(&insert).min(end);
        let typed = String::from(&self.buffer_state.text[from..end]);
        if typed.is_empty() {
            return Some(Effect::Moved);
        }
        if let Some(at) = insert.cursor {
            self.window.cursor = self.buffer_state.text.floor_char_boundary(at);
        }
        let mut edits: Vec<_> = self
            .block_rows(insert.block)
            .skip(1)
            .filter_map(|row| row.block_column(&insert))
            .map(|edge| {
                let (at, gap, tail) = self.insertion(edge);
                let len = usize::from(tail != 0);
                edited(at, len, padded(gap, &typed, tail), true)
            })
            .collect();
        if edits.is_empty() {
            return Some(Effect::Moved);
        }
        let (from, len, new) = spliced(&self.buffer_state.text, &edits);
        self.swap(from, len, &new);
        edits.reverse();
        self.trial.block = Some(insert);
        Some(Effect::Edits(edits))
    }

    /// Whether the letters typed go to the other rows on Esc.
    #[must_use]
    pub const fn inserts_block(&self) -> bool {
        self.window.block.is_some()
    }

    /// The undo step ends, inside a block insert too.
    pub(crate) const fn parted(&mut self) {
        if self.joining
            && let Some(insert) = &mut self.window.block
        {
            insert.before.own = false;
        }
        self.joining = false;
    }

    /// `I` inside a character types before it, left of the block.
    /// Only the text from the left edge on is for the other rows,
    /// except after `$`, where Neovim copies all of it.
    fn copied_from(&self, insert: &BlockInsert) -> usize {
        let Block { left, right, .. } = insert.block;
        let start = self.line_start(insert.from);
        let before = &self.buffer_state.text[start..insert.from];
        if right == usize::MAX || self.block_cells(before) >= left {
            return insert.from;
        }
        edge(self, start, 0, left).at
    }

    /// Inside a tab, split its cells around the insertion. Inside a
    /// wide character, pad up to the requested cell and keep it whole.
    fn insertion(&self, edge: Edge) -> (usize, usize, usize) {
        let tab = self.char_at(edge.at) == Some('\t');
        (edge.at, edge.before, if tab { edge.after } else { 0 })
    }

    pub(crate) fn block_insertion(
        &self,
        start: usize,
        cell: usize,
    ) -> (usize, usize, usize) {
        let edge = edge(self, start, 0, cell);
        let (at, gap, tail) = self.insertion(edge);
        (at, gap + cell - edge.cell, tail)
    }
}

impl Row {
    fn block_column(&self, insert: &BlockInsert) -> Option<Edge> {
        if !insert.append {
            return (self.left.cell == insert.block.left).then_some(self.left);
        }
        let mut edge = self.right;
        if insert.block.right != usize::MAX && edge.cell < insert.block.right {
            edge.before = insert.block.right - edge.cell;
        }
        Some(edge)
    }
}
