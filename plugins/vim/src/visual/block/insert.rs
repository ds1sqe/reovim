//! Copy the first line's insertion to the same cell on the other lines.

use crate::edits::spliced;
use crate::limit::Before;

use super::{
    Block, Edge, Effect, Mode, Row, String, Vec, Vim, edge, edited, padded,
};

use crate::{Pos, counted};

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
    /// The bytes before and after `from` on its line, to tell what was
    /// typed there from the line it left.
    around: (usize, usize),
    /// The line and the byte of it that the insert is at for the other
    /// rows, once a key moved: where typing went on after the move.
    moved: Option<(usize, usize)>,
    /// Where typing went on last.
    last: (usize, usize),
    /// The widest line's cells, for `$A`.
    width: usize,
    typed: bool,
    /// Typing went on further right. That does not move the insert, and
    /// as in Neovim no later move does.
    held: bool,
}

impl BlockInsert {
    /// A key moved the cursor: the text before it may not be the text
    /// typed any more.
    pub(crate) fn left(&mut self) {
        self.moved.get_or_insert((self.block.first, self.around.0));
    }

    /// The first edit since the insert began or was moved in, at a line
    /// and a byte of it.
    fn typed_from(&mut self, at: (usize, usize)) {
        self.last = at;
        let right = self.moved.is_some_and(|moved| at.1 > moved.1);
        self.held |= self.typed && right;
        if !self.held {
            self.moved = self.moved.and(Some(at));
        }
        self.typed = true;
    }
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
        let effect = if pad == 0 {
            Effect::Moved
        } else {
            self.edit(from, 0, " ".repeat(pad))
        };
        let cursor = Some(row.left.at);
        self.begin_block_insert(before, block, append, cursor, from + pad);
        effect
    }

    /// An edit that joins none before it, of `len` bytes at `at`.
    pub(crate) fn typed_in_block(&mut self, at: usize, len: usize) {
        let Pos { line, column } = self.pos_at(at);
        if let Some(block) = &mut self.window.block {
            block.typed_from((line, column + len));
        }
    }

    pub(super) fn begin_block_insert(
        &mut self,
        before: Before,
        block: Block,
        append: bool,
        cursor: Option<usize>,
        from: usize,
    ) {
        let around = (from - self.line_start(from), self.line_end(from) - from);
        self.window.block = Some(BlockInsert {
            before,
            block,
            append,
            cursor,
            from,
            around,
            moved: None,
            last: (block.first, around.0),
            width: self
                .block_rows(block)
                .map(|row| row.right.cell)
                .max()
                .unwrap_or(0),
            typed: false,
            held: false,
        });
        self.window.cursor = from;
        self.mode = Mode::Insert;
        self.indent = None;
    }

    /// The text typed on the first row, copied to the others. `None`
    /// when nothing was, and the insert ends where it is, as any other.
    pub(crate) fn finish_block(
        &mut self,
        insert: BlockInsert,
    ) -> Option<Effect> {
        let (insert, typed) = if let Some(at) = insert.moved {
            self.typed_around(insert, at)?
        } else {
            let typed = self.typed_after(&insert)?;
            (insert, typed)
        };
        let back = self.stepped_back();
        let mut cursor = insert.cursor.unwrap_or(back);
        let places: Vec<_> = self
            .block_rows(insert.block)
            .skip(1)
            .filter_map(|row| row.block_column(&insert))
            .map(|edge| self.insertion(edge))
            .collect();
        let size = places.iter().fold(0, |size: usize, (_, gap, tail)| {
            size.saturating_add(gap + typed.len() + tail)
        });
        if !self.room(size, 1) {
            // Nothing is put in, which would have told it.
            self.trial.joining = self.joining;
            self.trial.block = Some(insert);
            return Some(Effect::Moved);
        }
        let mut edits: Vec<_> = places
            .into_iter()
            .map(|(at, gap, tail)| {
                let len = usize::from(tail != 0);
                edited(at, len, padded(gap, &typed, tail), true)
            })
            .collect();
        if edits.is_empty() {
            self.window.cursor =
                self.buffer_state.text.floor_char_boundary(cursor);
            return Some(Effect::Moved);
        }
        // A move may have left the cursor on a line further down, where it
        // keeps its column.
        cursor += edits
            .iter()
            .filter(|edit| self.line_end(counted(edit.at)) < cursor)
            .map(|edit| edit.text.len() - counted(edit.len))
            .sum::<usize>();
        let back = self.position_of(back);
        let (from, len, new) = spliced(&self.buffer_state.text, &edits);
        self.swap(from, len, &new);
        self.window.cursor = self.buffer_state.text.floor_char_boundary(cursor);
        // Its lines stay where they are, and marks on them for a redo.
        edits.reverse();
        if self.joining || insert.cursor.is_none() {
            let last = self.buffer_state.undone.before.last_mut();
            let _marked = last.map(|change| change.in_place = true);
        } else {
            // A move was last: as nvim, `u` takes the copies back first.
            edits[0].join = false;
            self.buffer_state.marks.in_place = true;
            self.buffer_state.undone.saved = Some(back);
        }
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
            insert.before.steps += 1;
        }
        self.joining = false;
    }

    /// The text from where the insert began to the cursor.
    fn typed_after(&self, insert: &BlockInsert) -> Option<String> {
        let (before, rest) = insert.around;
        // Keys may have left it in the middle of a character, or on the
        // next line.
        if !self.buffer_state.text.is_char_boundary(insert.from)
            || self.line_end(insert.from) < self.window.cursor
        {
            return None;
        }
        let len = self.line_end(insert.from) - self.line_start(insert.from);
        // As nvim, no more than the line grew by: `<Del>` takes some back.
        let grown = len.checked_sub(before + rest)?;
        let end = self.window.cursor.min(insert.from + grown);
        let end = self.buffer_state.text.floor_char_boundary(end);
        let from = self.copied_from(insert).min(end);
        let whole = String::from(&self.buffer_state.text[from..end]);
        (insert.from <= end && !whole.is_empty()).then_some(whole)
    }

    /// The same after a move, `went` being where the insert is now. As
    /// nvim, that is as many bytes as the line grew by: from there on when
    /// `I` went on further right, or `A` left of the block, and the other
    /// rows then get them at that column.
    fn typed_around(
        &self,
        mut insert: BlockInsert,
        went: (usize, usize),
    ) -> Option<(BlockInsert, String)> {
        let line = self.line_at(insert.block.first)?;
        let (before, rest) = insert.around;
        let end = self.line_end(line);
        let len = end - line;
        let len = len.checked_sub(before + rest).filter(|len| *len > 0)?;
        // Keys may have left either in the middle of a character.
        let floor =
            |at: usize| self.buffer_state.text.floor_char_boundary(at.min(end));
        let (at, mut start) = (floor(line + went.1), floor(line + before));
        // Typing on a line above moved this one.
        let after = |to: usize| to + line - (insert.from - before);
        insert.cursor = insert.cursor.map(after);
        insert.from = start;
        let left = insert.cursor;
        if left.is_some() && self.line_start(self.window.cursor) != line {
            return None;
        }
        let append = insert.append;
        let least = if append { 0 } else { start };
        let leftward =
            !append && insert.block.right != usize::MAX && at <= start;
        let to_end = insert.block.right == usize::MAX;
        let first = insert.block.first;
        let (row, typed_at) = insert.last;
        if to_end && append && row == first && typed_at < before {
            // As nvim, as far left of the widest line's end, and at the
            // end of a line that is shorter.
            let back = before - typed_at;
            let right = insert.width.checked_sub(back).filter(|n| *n > 0)?;
            insert.block.left = insert.block.left.min(right);
            insert.block.right = right;
            insert.width = 0;
            start = floor(line + typed_at);
            insert.cursor = left.map(|left| left.min(start));
        }
        if to_end && !append && went.0 == first {
            insert.cursor = left.map(|left| left.min(at));
        }
        let moved = |left| if append { at <= left } else { at != start };
        if !to_end && went.0 == first && left.is_some_and(moved) {
            insert.cursor = Some(at);
        }
        if !to_end && !leftward && went.0 == first && left.is_some_and(moved) {
            start = at.max(least);
            insert = self.begun_at(insert, line, start);
        }
        let stop = if leftward {
            // A tab may take up what was typed left of the block.
            start = edge(self, line, 0, insert.block.left).at;
            floor(end - rest).max(start)
        } else {
            floor(start + len)
        };
        let from = if start == insert.from {
            self.copied_from(&insert)
        } else {
            start
        };
        // Never on into the next line.
        let typed = self.buffer_state.text.get(from..stop)?;
        (!typed.is_empty()).then(|| (insert, String::from(typed)))
    }

    /// `insert`, had it begun at `at` of `line`.
    fn begun_at(
        &self,
        mut insert: BlockInsert,
        line: usize,
        at: usize,
    ) -> BlockInsert {
        let left = self.cells(line, at);
        insert.block.left = left;
        insert.block.right = insert.block.right.max(left);
        insert.append = false;
        insert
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
        let to_end = insert.block.right == usize::MAX || insert.width == 0;
        if !to_end && edge.cell < insert.block.right {
            edge.before = insert.block.right - edge.cell;
        }
        Some(edge)
    }
}
