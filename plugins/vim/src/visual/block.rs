//! One half-open interval of screen cells, intersected with each line.
//! The same cuts drive drawing, register contents and edits.

mod insert;
mod shift;

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use reovim_client_api::{combining, width, window};
use reovim_sdk::sgr;

use crate::limit::Before;
use crate::motion::next_cell;
use crate::operator::{Operator, Took};
use crate::{Effect, Kind, Mode, Put, Register, Vim, counted, edited};

pub use insert::BlockInsert;

#[derive(Clone, Copy, Debug)]
struct Block {
    first: usize,
    last: usize,
    left: usize,
    // Exclusive, or usize::MAX for a separate end on every line.
    right: usize,
}

/// A boundary between cells. Inside a character, at..through covers
/// the character and before/after count its cells on each side.
#[derive(Clone, Copy, Debug)]
struct Edge {
    at: usize,
    through: usize,
    cell: usize,
    before: usize,
    after: usize,
}

impl Edge {
    fn tab_cells(self, vim: &Vim, keep: usize) -> u8 {
        if keep > 0 && vim.char_at(self.at) == Some('\t') {
            u8::try_from(keep).unwrap_or(u8::MAX)
        } else {
            0
        }
    }

    const fn boundary(at: usize, cell: usize) -> Self {
        Self { at, through: at, cell, before: 0, after: 0 }
    }
}

struct Row {
    start: usize,
    left: Edge,
    right: Edge,
}

impl Row {
    const fn bytes(&self) -> Range<usize> {
        self.left.at..self.right.through
    }

    const fn width(&self) -> usize {
        self.right.cell - self.left.cell
    }

    fn yank(&self, text: &str, out: &mut String, block: Block, width: usize) {
        if self.left.cell < block.left {
            // A $ yank includes the end cell in the padding of a
            // line strictly short of the left edge.
            let pad = width + usize::from(block.right == usize::MAX);
            out.extend(core::iter::repeat_n(' ', pad));
        } else if self.left.at == self.right.at {
            // Both edges can fall inside the same tab.
            out.extend(core::iter::repeat_n(' ', self.width()));
        } else {
            out.extend(core::iter::repeat_n(' ', self.left.after));
            out.push_str(&text[self.left.through..self.right.at]);
            out.extend(core::iter::repeat_n(' ', self.right.before));
        }
    }

    fn filled(&self, c: char, right: usize) -> Option<(Range<usize>, String)> {
        let cells = self.width();
        if cells == 0 {
            return None;
        }
        let mut text: String =
            core::iter::repeat_n(c, cells / width(c)).collect();
        if self.right.cell == right && !cells.is_multiple_of(width(c)) {
            text.push(' ');
        }
        Some(self.replace(&text))
    }

    /// Keep the cells outside the block when an edit splits a tab or
    /// wide character.
    fn replace(&self, text: &str) -> (Range<usize>, String) {
        (self.bytes(), padded(self.left.before, text, self.right.after))
    }

    fn span(&self, vim: &Vim, end_cell: bool) -> window::Span {
        let head = self.left.tab_cells(vim, self.left.before);
        let tail = self.right.tab_cells(vim, self.right.after);
        let to = self.right.through + usize::from(end_cell);
        window::Span {
            from: self.left.at as u64,
            to: to as u64,
            style: sgr::clipped_selection(head, tail),
        }
    }
}

fn padded(left: usize, text: &str, right: usize) -> String {
    let mut result = String::with_capacity(left + text.len() + right);
    result.extend(core::iter::repeat_n(' ', left));
    result.push_str(text);
    result.extend(core::iter::repeat_n(' ', right));
    result
}

const fn advance(cell: usize, c: char, stop: usize) -> usize {
    if cell > 0 && combining(c) { cell } else { next_cell(cell, c, stop) }
}

impl Vim {
    pub(crate) fn block_cells(&self, text: &str) -> usize {
        let stop = self.tabstop();
        text.chars().fold(0, |cell, c| advance(cell, c, stop))
    }

    pub(super) fn corner(&self, mut at: usize) -> (usize, Range<usize>) {
        let pos = self.pos_at(at);
        let start = at - pos.column;
        while at > start && self.char_at(at).is_some_and(combining) {
            at = self.prev_char(at);
        }
        let left = self.block_cells(&self.buffer_state.text[start..at]);
        let c = self.char_at(at).unwrap_or('\n');
        (pos.line, left..next_cell(left, c, self.tabstop()))
    }

    fn corners(&self) -> Block {
        let (a, anchor) = self.corner(self.window.anchor);
        let (c, cursor) = self.corner(self.window.cursor);
        Block {
            first: a.min(c),
            last: a.max(c),
            left: anchor.start.min(cursor.start),
            right: if self.window.to_end {
                usize::MAX
            } else {
                anchor.end.max(cursor.end)
            },
        }
    }

    fn block_range(&self, start: usize, block: Block) -> Row {
        let left = edge(self, start, 0, block.left);
        let right = edge(self, left.at, left.cell - left.before, block.right);
        Row { start, left, right }
    }

    fn block_rows(&self, block: Block) -> impl Iterator<Item = Row> {
        let mut start = self.line_at(block.first);
        (block.first..=block.last).map_while(move |_| {
            let row = self.block_range(start?, block);
            let end = self.line_end(row.right.through);
            start = (end < self.bound()).then_some(end + 1);
            Some(row)
        })
    }

    pub(super) fn block_start(&self) -> usize {
        self.block_from().0
    }

    /// Where the block's first row begins, and the cells of a split tab
    /// or wide character before it, which a delete leaves as spaces.
    pub(crate) fn block_from(&self) -> (usize, usize) {
        let block = self.corners();
        let start = self.line_at(block.first).unwrap_or(0);
        let left = edge(self, start, 0, block.left);
        (left.at, left.before)
    }

    pub(super) fn block_spans(
        &self,
        top: usize,
        height: usize,
    ) -> Vec<window::Span> {
        let block = self.corners();
        let shown = Block {
            first: block.first.max(top),
            last: block.last.min(top.saturating_add(height - 1)),
            ..block
        };
        (shown.first..)
            .zip(self.block_rows(shown))
            .map(|(line, row)| {
                // A corner past its line's text shows one selected cell
                // there. With `$` it must end at the left edge.
                let corner = line == block.first || line == block.last;
                let to_end = block.right == usize::MAX;
                let reached = row.left.cell == block.left;
                let shown = corner && (!to_end || reached);
                row.span(self, shown && row.width() == 0)
            })
            .collect()
    }

    fn block_register(&self, block: Block, rows: &[Row]) -> Register {
        let to_end = block.right == usize::MAX;
        let width = if to_end {
            rows.iter().map(Row::width).max().unwrap_or(0).max(1)
        } else {
            block.right - block.left
        };
        let mut text = String::new();
        for row in rows {
            row.yank(&self.buffer_state.text, &mut text, block, width);
            text.push('\n');
        }
        text.pop();
        Register { text, kind: Kind::Block(width) }
    }

    /// The block's rows as a yank takes them.
    pub(super) fn block_text(&self) -> String {
        let block = self.corners();
        let rows: Vec<_> = self.block_rows(block).collect();
        self.block_register(block, &rows).text
    }

    pub(super) fn block_operate(&mut self, op: Operator, n: usize) -> Effect {
        let block = self.corners();
        let rows: Vec<_> = self.block_rows(block).collect();
        let before = (op == Operator::Change).then(|| self.before_block(true));
        self.take_visual();
        let Some(first) = rows.first() else { return Effect::Moved };
        self.window.cursor = first.left.at;
        self.clamp();
        match op {
            Operator::Yank => {
                self.store(self.block_register(block, &rows), Took::Yank);
                self.yank = Some(
                    rows.iter().map(|r| (r.left.at, r.right.through)).collect(),
                );
                Effect::Moved
            }
            Operator::Delete | Operator::Change => {
                self.block_removed(before, block, &rows)
            }
            Operator::ShiftRight | Operator::ShiftLeft => {
                self.block_shifted(&rows, block.left, op, n)
            }
            _ => self.block_recased(&rows, op),
        }
    }

    fn block_removed(
        &mut self,
        change: Option<Before>,
        block: Block,
        rows: &[Row],
    ) -> Effect {
        // As nvim: a delete of one empty line leaves the register.
        let nothing =
            rows.len() == 1 && self.line_end(rows[0].start) == rows[0].start;
        if change.is_none() && nothing {
            self.pending.register = None;
        } else {
            let taken = self.block_register(block, rows);
            self.store(taken, Took::Delete { one: false });
        }
        let effect = self.replace_block(rows, block.left, "");
        self.window.cursor = rows[0].left.at + rows[0].left.before;
        if let Some(before) = change {
            let from = self.window.cursor;
            self.begin_block_insert(before, block, false, None, from);
        } else {
            self.clamp();
        }
        effect
    }

    /// `[`, `]` and `.` go around every row, also one that is too short
    /// or stays the same.
    fn block_recased(&mut self, rows: &[Row], op: Operator) -> Effect {
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return Effect::Moved;
        };
        let open = self.pos_at(first.left.at);
        // A letter may take other bytes in its new case, so the end is
        // kept from the end of the text.
        let after = self.buffer_state.text.len() - last.right.through;
        let effect = self.block_edits(rows, |vim, row| {
            let range = row.left.through..row.right.at;
            let source = vim.buffer_state.text.get(range.clone())?;
            let text: String = source
                .chars()
                .map(|c| crate::operator::recase(op, c))
                .collect();
            (source != text).then_some((range, text))
        });
        let end = self.buffer_state.text.len() - after;
        let close = self.last_char_before(end, self.line_start(end));
        let close = self.pos_at(close);
        if effect == Effect::Edits(Vec::new()) {
            let marks = [('[', open), (']', close)];
            self.buffer_state.marks.local.extend(marks);
            return self.nothing_changed();
        }
        self.buffer_state.marks.around = Some((open, close));
        effect
    }

    pub(super) fn block_replace(&mut self, c: char) -> Effect {
        let block = self.corners();
        let rows: Vec<_> = self.block_rows(block).collect();
        self.take_visual();
        let Some(first) = rows.first() else { return Effect::Moved };
        let effect =
            self.block_edits(&rows, |_, row| row.filled(c, block.right));
        self.window.cursor = first.left.at;
        self.clamp();
        self.joining = false;
        effect
    }

    fn replace_block(
        &mut self,
        rows: &[Row],
        left: usize,
        text: &str,
    ) -> Effect {
        self.block_edits(rows, |_, row| {
            let reached = row.left.cell == left;
            (reached && (!text.is_empty() || row.width() > 0))
                .then(|| row.replace(text))
        })
    }

    /// Apply bottom-up so that earlier rows keep their byte offsets.
    fn block_edits(
        &mut self,
        rows: &[Row],
        change: impl Fn(&Self, &Row) -> Option<(Range<usize>, String)>,
    ) -> Effect {
        let mut edits: Vec<_> = rows
            .iter()
            .rev()
            .filter_map(|row| change(self, row))
            .enumerate()
            .map(|(i, (range, text))| {
                edited(range.start, range.len(), text, i != 0)
            })
            .collect();
        for edit in &mut edits {
            let (at, len) = (counted(edit.at), counted(edit.len));
            self.owed_eol(at, len, &mut edit.text);
            self.swap(at, len, &edit.text);
        }
        self.joining = !edits.is_empty();
        self.buffer_state.marks.in_place = self.joining;
        Effect::Edits(edits)
    }
}

/// Stop at the line end if the requested column is out of reach.
fn edge(vim: &Vim, start: usize, mut cell: usize, goal: usize) -> Edge {
    let text = &vim.buffer_state.text;
    let stop = vim.tabstop();
    for (by, c) in text[start..].char_indices() {
        let at = start + by;
        if c == '\n' {
            return Edge::boundary(at, cell);
        }
        let next = advance(cell, c, stop);
        if next > goal {
            return cut(text, at, c, cell..next, goal);
        }
        cell = next;
    }
    Edge::boundary(text.len(), cell)
}

fn cut(
    text: &str,
    at: usize,
    c: char,
    cells: Range<usize>,
    goal: usize,
) -> Edge {
    if goal == cells.start {
        return Edge::boundary(at, goal);
    }
    let tail = text[at + c.len_utf8()..].trim_start_matches(combining);
    Edge {
        at,
        through: text.len() - tail.len(),
        cell: goal,
        before: goal - cells.start,
        after: cells.end - goal,
    }
}

impl Vim {
    pub(super) fn paste_over_block(
        &mut self,
        register: Register,
        put: Put,
    ) -> Effect {
        let remember = put.remembers();
        let (lowercase, n) = (put.lowercase, put.count);
        let block = self.corners();
        let rows: Vec<_> = self.block_rows(block).collect();
        let row = self.pos_at(self.window.cursor).line;
        self.take_visual();
        let Some(first) = rows.first() else { return Effect::Moved };
        let pieces =
            rows.iter().map(|row| &self.buffer_state.text[row.bytes()]);
        let unchanged = match register.kind {
            Kind::Line => false,
            Kind::Block(_) => pieces.eq(register.text.split('\n')),
            Kind::Char => {
                rows.iter().filter(|row| row.left.cell == block.left).all(
                    |row| self.buffer_state.text[row.bytes()] == register.text,
                )
            }
        };
        let put = register.text.split('\n').count();
        // As nvim, `p` puts lines below the row the cursor was on. `P` puts
        // them above the block, but below its first row when that row ends
        // with the block: the cursor is then before it.
        let below = first.left.at > first.start
            && first.right.through == self.line_end(first.start);
        let last = match register.kind {
            Kind::Line if lowercase => block.last.max(row + put),
            Kind::Line => {
                block.last.max(block.first + put - usize::from(!below))
            }
            _ => block.last,
        };
        self.remember_put(block.first, last, unchanged);
        if let Some(put) = &mut self.buffer_state.undone.put {
            put.back = match register.kind {
                Kind::Block(_) => None,
                Kind::Line if lowercase => Some(block.last.max(row + 1)),
                _ => Some(block.last.max(block.first + 1)),
            };
        }
        if remember {
            let taken = self.block_register(block, &rows);
            self.store(taken, Took::Delete { one: false });
        }
        let Register { text, kind } = register;
        let start = first.left.at + first.left.before;
        if kind == Kind::Char {
            return self.put_on_rows(&rows, block.left, &text, (start, n));
        }
        let removed = self.replace_block(&rows, block.left, "");
        self.window.cursor = start;
        if let Kind::Block(width) = kind {
            return self.block_in_place(removed, &text, width, n);
        }
        // As nvim, beside the row itself, also in a closed fold. The folds
        // are still those of the text before the block was taken out.
        let after = lowercase || below;
        let row = if lowercase { row } else { block.first };
        let at = self.line_at(row).unwrap_or(start);
        let edge = if after { self.line_end(at) } else { at };
        let put = self.put_lines(edge, after, 1, &text);
        self.put_ended(&put);
        one_change(removed, put)
    }

    /// `text`, which a count `n` made, in place of the block on every row;
    /// the first of them is at `start`.
    fn put_on_rows(
        &mut self,
        rows: &[Row],
        left: usize,
        text: &str,
        (start, n): (usize, usize),
    ) -> Effect {
        let copies = rows.iter().filter(|row| row.left.cell == left).count();
        if !self.room(text.len().saturating_mul(copies), n) {
            return Effect::Moved;
        }
        let effect = self.replace_block(rows, left, text);
        self.window.cursor = block_put_cursor(start, text);
        self.clamp();
        let ends = [start, self.window.cursor].map(|at| self.pos_at(at));
        self.put_spans(ends.into());
        self.joining = false;
        effect
    }

    /// A block put `n` times at the cursor, where `removed` made room.
    pub(super) fn block_in_place(
        &mut self,
        removed: Effect,
        text: &str,
        width: usize,
        n: usize,
    ) -> Effect {
        let put = self.paste_block(false, n, text, width);
        self.put_ended(&put);
        one_change(removed, put)
    }
}

/// What a selection lost and what it was given, undone together.
fn one_change(removed: Effect, put: Effect) -> Effect {
    let mut edits = Vec::new();
    crate::collect(&mut edits, removed);
    crate::collect(&mut edits, put);
    for (i, edit) in edits.iter_mut().enumerate() {
        edit.join = i > 0;
    }
    Effect::Edits(edits)
}

/// The last character put in the first row, with its marks.
fn block_put_cursor(start: usize, text: &str) -> usize {
    if text.contains('\n') {
        return start;
    }
    let base = text.trim_end_matches(combining);
    base.char_indices().next_back().map_or(start, |(at, _)| start + at)
}
