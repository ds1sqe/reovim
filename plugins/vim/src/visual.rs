//! Visual modes: a selection the operators take as their span, drawn
//! before the operator comes. `v` by chars, `V` by lines, Ctrl-V by
//! a block of columns.

use alloc::string::String;
use alloc::vec::Vec;

use crate::operator::{Extent, Operator, Span, Took};
use crate::{
    Effect, Key, Kind, Mode, Motion, Put, Register, Vim, VisualPut, edited,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visual {
    Char,
    Line,
    Block,
}

/// A selection, kept for `gv`: its ends are the marks `<` and `>`,
/// which an edit since moves with the text, `backward` saying which
/// end was the cursor's, `want` the column it wanted there, as nvim's
/// `vi_curswant` keeps it.
#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub kind: Visual,
    pub want: usize,
    pub backward: bool,
}

/// An insert on the first line of a block, to be copied onto the
/// others at Esc: `I`, `A` and `c` in block mode.
#[derive(Clone, Copy, Debug)]
pub struct BlockInsert {
    first: usize,
    last: usize,
    /// The column the typing goes to on every line.
    column: usize,
    /// The block's left column, where the cursor ends.
    left: usize,
    to_end: bool,
    /// Where the typing began.
    from: usize,
}

impl Vim {
    /// `v`, `V` or Ctrl-V: into that mode, another kind switches, the
    /// same kind leaves. The want is kept through all three, as nvim's
    /// `nv_visual` never touches `curswant`; Esc alone sets it again.
    pub(crate) fn enter_visual(&mut self, kind: Visual) -> Effect {
        self.tree_selected = None;
        self.keep_want = true;
        match self.mode {
            Mode::Visual(current) if current == kind => self.leave_visual(),
            Mode::Visual(_) => {
                self.mode = Mode::Visual(kind);
                Effect::Moved
            }
            _ => {
                self.start_visual(kind, self.window.cursor);
                Effect::Moved
            }
        }
    }

    /// The starting position survives `o`, text objects and changes
    /// of Visual mode, all of which can move the selection's ends.
    pub(super) fn start_visual(&mut self, kind: Visual, at: usize) {
        self.window.visual_origin = self.pos_at(at);
        self.window.anchor = at;
        self.mode = Mode::Visual(kind);
    }

    /// Back to normal mode, the selection kept for `gv`: `<` and `>`
    /// set to its real low and high ends, which then move with the
    /// text. `V`'s own whole-line reading (`<` at column 0, `>` at
    /// MAXCOL) is `found_mark`'s to give a direct read of them, not
    /// stored here: `gv` needs the real columns back, the ones typing
    /// or a motion left the selection at, not the line's own bounds.
    pub(crate) fn leave_visual(&mut self) -> Effect {
        self.tree_selected = None;
        if let Mode::Visual(kind) = self.mode {
            let backward = self.window.cursor < self.window.anchor;
            let (lo, hi) = self.ends();
            let (lo, hi) = (self.pos_at(lo), self.pos_at(hi));
            self.buffer_state.marks.local.insert('<', lo);
            self.buffer_state.marks.local.insert('>', hi);
            self.buffer_state.last_visual =
                Some(Selection { kind, want: self.window.want, backward });
        }
        self.mode = Mode::Normal;
        self.clamp();
        Effect::Moved
    }

    /// `gv`: the last selection again, its ends read from `<` and
    /// `>`, wherever an edit since has moved them, and its want back
    /// with them, as nvim's `nv_gv_cmd` restores `vi_curswant`: a `$`
    /// selection reaches every line's end again.
    pub(crate) fn reselect(&mut self) -> Effect {
        let Some(last) = self.buffer_state.last_visual else {
            return Effect::Nothing;
        };
        let (Some(&lo), Some(&hi)) = (
            self.buffer_state.marks.local.get(&'<'),
            self.buffer_state.marks.local.get(&'>'),
        ) else {
            return Effect::Nothing;
        };
        let (lo, hi) = (self.byte_at(lo), self.byte_at(hi));
        let (anchor, cursor) = if last.backward { (hi, lo) } else { (lo, hi) };
        self.start_visual(last.kind, self.window.cursor);
        self.window.anchor = anchor.min(self.bound());
        self.window.cursor = cursor.min(self.bound());
        self.window.want = last.want;
        self.keep_want = true;
        Effect::Moved
    }

    /// One key in visual mode `kind`.
    pub(crate) fn visual(&mut self, kind: Visual, key: Key) -> Effect {
        if self.digit(key) {
            return Effect::Nothing;
        }
        let count = core::mem::take(&mut self.pending.count);
        let n = count.max(1);
        if let Some(first) = self.pending.key.take() {
            return self.visual_second(first, key, count);
        }
        if let Some(motion) = Motion::of(key, count) {
            return self.visual_motion(motion, n);
        }
        match key {
            Key::Ctrl(c @ ('f' | 'b' | 'd' | 'u' | 'e' | 'y')) => {
                self.scroll_command(c, count)
            }
            Key::Ctrl('w') => self.window_prefix(count),
            Key::Char(
                first @ ('g' | 'f' | 't' | 'F' | 'T' | 'i' | 'a' | 'r' | '"'
                | '\'' | '`' | 'z'),
            ) => self.wait(first, count),
            Key::Esc => self.leave_visual(),
            Key::Char('v') => self.enter_visual(Visual::Char),
            Key::Char('V') => self.enter_visual(Visual::Line),
            Key::Ctrl('v') => self.enter_visual(Visual::Block),
            Key::Char('o') => {
                core::mem::swap(
                    &mut self.window.anchor,
                    &mut self.window.cursor,
                );
                Effect::Moved
            }
            Key::Char('d' | 'x') => {
                self.visual_operate(kind, Operator::Delete, n)
            }
            Key::Char('c' | 's') => {
                self.visual_operate(kind, Operator::Change, n)
            }
            Key::Char('y') => self.visual_operate(kind, Operator::Yank, n),
            Key::Char('>') => {
                self.visual_operate(kind, Operator::ShiftRight, n)
            }
            Key::Char('<') => self.visual_operate(kind, Operator::ShiftLeft, n),
            Key::Char('u') => self.visual_operate(kind, Operator::Lower, n),
            Key::Char('U') => self.visual_operate(kind, Operator::Upper, n),
            Key::Char('~') => self.visual_operate(kind, Operator::Toggle, n),
            Key::Char('J') => self.visual_join(),
            Key::Char('p') => self.visual_paste(kind, true),
            Key::Char('P') => self.visual_paste(kind, false),
            Key::Char('I') if kind == Visual::Block => self.block_insert(false),
            Key::Char('A') if kind == Visual::Block => self.block_insert(true),
            Key::Char(c @ ('/' | '?' | ':')) => self.prompt(c, count),
            _ => Effect::Nothing,
        }
    }

    fn visual_second(&mut self, first: char, key: Key, count: usize) -> Effect {
        if first == '\u{17}' {
            return self.window_second(key, count);
        }
        let n = count.max(1);
        match (first, key) {
            ('z', Key::Char(c @ ('l' | 'h' | 's' | 'e'))) => {
                return self.side_command(c, count);
            }
            ('z', Key::Char(c @ ('t' | 'z' | 'b'))) => {
                return self.align_command(c, count);
            }
            ('r', Key::Char(c)) => return self.visual_replace(c),
            ('"', Key::Char(name)) => return self.named(name, count),
            ('i' | 'a', Key::Char(kind)) => {
                return self.extend(first == 'i', kind, n);
            }
            _ => {}
        }
        let motion = self.pair(first, key, count);
        motion.map_or(Effect::Nothing, |motion| self.visual_motion(motion, n))
    }

    /// A motion moves the cursor end of the selection; `$` takes the
    /// line's end itself, newline included.
    pub(crate) fn visual_motion(&mut self, motion: Motion, n: usize) -> Effect {
        if let Some(effect) = self.row_wanting(motion, n) {
            return effect;
        }
        if !matches!(motion, Motion::ScreenDown | Motion::ScreenUp) {
            self.row_want = None;
        }
        // The same door `motion` opens with: a search that cannot be
        // answered leaves before the selection moves at all.
        if let Some(effect) = self.wanting(motion, n) {
            return effect;
        }
        if motion == Motion::LineEnd {
            self.repeat(n - 1, |v| v.vertical(true));
            let effect = self.go(self.line_end(self.window.cursor));
            self.window.want = usize::MAX;
            self.keep_want = true;
            return effect;
        }
        self.move_by(motion, n)
    }

    /// `iw`, `ap` and the like: the object under the cursor joins the
    /// selection; a paragraph makes it linewise.
    pub(crate) fn extend(
        &mut self,
        inner: bool,
        kind: char,
        n: usize,
    ) -> Effect {
        if let Some(effect) = self.tree_wanting(inner, kind, n, true) {
            return effect;
        }
        let (lo, hi) = self.ends();
        let lines = self.mode == Mode::Visual(Visual::Line);
        // A selection already made grows by the object after it: the
        // line after its last when it holds whole lines, else the
        // char after its end.
        let at = match (lo == hi, lines) {
            (true, _) => self.window.cursor,
            (false, true) => self.line_end(hi) + 1,
            (false, false) => self.forward_char(hi),
        };
        let at = at.min(self.bound());
        let here = core::mem::replace(&mut self.window.cursor, at);
        let span = self.object_span(inner, kind, n);
        self.window.cursor = here;
        let Some((from, to, span_kind)) = span else { return Effect::Nothing };
        let last = if span_kind == Extent::Linewise {
            // Whole lines leave the cursor at the last line's start,
            // as nvim's paragraph does.
            self.line_start(to)
        } else {
            self.prev_char(to.max(from + 1))
        };
        if span_kind == Extent::Linewise {
            self.mode = Mode::Visual(Visual::Line);
        }
        self.window.anchor = if lo == hi { from } else { lo.min(from) };
        self.window.cursor = if lo == hi { last } else { hi.max(last) };
        Effect::Moved
    }

    /// The selection as an operator's span: chars through the cursor's
    /// (a newline included after `$`), or whole lines.
    ///
    /// The last line's end is `bound`, not the text's: nvim's buffer
    /// has no line break after its last line for `op_delete` or
    /// `op_yank` to take, the one the file ends with being
    /// `fixeol`'s, so a charwise selection reaching that line's NUL
    /// takes no newline where an inner line's does.
    fn selection(&self, kind: Visual) -> Span {
        let (lo, hi) = self.ends();
        match kind {
            // A `V` selection begins at its first line's start.
            Visual::Line => (self.line_start(lo), hi, Extent::Linewise),
            _ => {
                (lo, self.forward_char(hi).min(self.bound()), Extent::Exclusive)
            }
        }
    }

    /// Where an operator over the selection puts the cursor: the
    /// first position of the operated text, nvim's `oap->start`,
    /// which `do_pending_operator` moves to, `w_set_curswant` with
    /// it, before the operator itself runs. Column 0 for `V`, and
    /// for Ctrl-V the block's left column on its first line, which
    /// is not the anchor's own column when the cursor is left of it.
    pub(crate) fn selection_start(&self, kind: Visual) -> usize {
        if kind == Visual::Block {
            let ((top, _), (left, _)) = self.corners();
            return self.at_column(self.line_at(top).unwrap_or(0), left);
        }
        self.selection(kind).0
    }

    /// The byte range of the block's columns on each of its lines,
    /// top to bottom; on a line short of the block's left column it
    /// is empty, at the line's end.
    fn block_ranges(&self) -> Vec<(usize, usize)> {
        let ((top, bottom), (left, right)) = self.corners();
        (top..=bottom)
            .filter_map(|line| self.line_at(line))
            .map(|start| self.block_range(start, left, right))
            .collect()
    }

    fn block_range(
        &self,
        start: usize,
        left: usize,
        right: usize,
    ) -> (usize, usize) {
        let end = self.line_end(start);
        let from = self.at_column(start, left);
        let to = if self.window.to_end {
            end
        } else {
            self.at_column(start, right + 1)
        };
        (from, to)
    }

    /// An operator over the selection, `n` being its count, which
    /// only a shift uses: `3>` shifts three times.
    fn visual_operate(
        &mut self,
        kind: Visual,
        op: Operator,
        n: usize,
    ) -> Effect {
        if kind == Visual::Block {
            return self.block_operate(op, n);
        }
        let (from, to, extent) = self.selection(kind);
        self.leave_visual();
        match op {
            Operator::ShiftRight | Operator::ShiftLeft => {
                self.shifted(from, to, op == Operator::ShiftRight, n)
            }
            _ => self.apply(op, (from, to, extent), false),
        }
    }

    /// An operator over the block: one edit per line, all one
    /// revision, applied bottom-up so no offset moves under another.
    fn block_operate(&mut self, op: Operator, n: usize) -> Effect {
        let ranges = self.block_ranges();
        if ranges.is_empty() {
            return self.leave_visual();
        }
        let (lines, (left, _)) = self.corners();
        self.leave_visual();
        let top_left = self.at_column(self.line_at(lines.0).unwrap_or(0), left);
        match op {
            Operator::Yank => {
                let register = self.block_register(&ranges);
                self.store(register, Took::Yank);
                self.yank = Some(ranges);
                self.window.cursor = top_left;
                Effect::Moved
            }
            Operator::Delete | Operator::Change => {
                self.block_removed(op, &ranges, lines, left)
            }
            Operator::ShiftRight | Operator::ShiftLeft => {
                let right = op == Operator::ShiftRight;
                self.block_shifted(&ranges, left, (right, n))
            }
            _ => self.block_recased(op, &ranges, top_left),
        }
    }

    /// The selection's byte ends, low then high.
    fn ends(&self) -> (usize, usize) {
        (
            self.window.anchor.min(self.window.cursor),
            self.window.anchor.max(self.window.cursor),
        )
    }

    /// The selection's first and last line, and its left and right
    /// column.
    fn corners(&self) -> ((usize, usize), (usize, usize)) {
        let (a, c) = (
            self.position_of(self.window.anchor),
            self.position_of(self.window.cursor),
        );
        ((a.0.min(c.0), a.0.max(c.0)), (a.1.min(c.1), a.1.max(c.1)))
    }

    /// `>` and `<` on a block, `times` over: the whitespace at the
    /// block's `left` column rebuilt `shiftwidth` cells wider or
    /// narrower, as nvim does; a line short of the column stays.
    fn block_shifted(
        &mut self,
        ranges: &[(usize, usize)],
        left: usize,
        (right, times): (bool, usize),
    ) -> Effect {
        let reaching: Vec<usize> = ranges
            .iter()
            .map(|&(from, _)| from)
            .filter(|&from| self.position_of(from).1 >= left)
            .collect();
        let mut edits = Vec::new();
        for from in reaching.into_iter().rev() {
            let (a, b, text) =
                self.block_shift_at(from, right, self.shiftwidth() * times);
            self.buffer_state.text.replace_range(a..b, &text);
            let join = !edits.is_empty();
            edits.push(edited(a, b - a, text, join));
        }
        let start = self.line_at(self.position_of(ranges[0].0).0).unwrap_or(0);
        self.window.cursor = self.at_column(start, left);
        self.clamp();
        self.joining = false;
        Effect::Edits(edits)
    }

    /// The whitespace to rebuild around the block's column `from`:
    /// a right shift takes the blanks before the column and grows
    /// them by `cells`, a left shift takes the blanks after it and
    /// shrinks them by up to `cells`; the range and its new text.
    fn block_shift_at(
        &self,
        from: usize,
        right: bool,
        cells: usize,
    ) -> (usize, usize, String) {
        let start = self.line_start(from);
        let blank = |c: char| c == ' ' || c == '\t';
        if right {
            let before = self.buffer_state.text[start..from]
                .trim_end_matches(blank)
                .len();
            let ws = start + before;
            let (a, b) = (self.cells(start, ws), self.cells(start, from));
            return (
                ws,
                from,
                crate::operator::whitespace(a, b + cells, self.tabstop()),
            );
        }
        let run = self.buffer_state.text[from..].len()
            - self.buffer_state.text[from..].trim_start_matches(blank).len();
        let ws = from + run;
        let (a, b) = (self.cells(start, from), self.cells(start, ws));
        (
            from,
            ws,
            crate::operator::whitespace(
                a,
                b - (b - a).min(cells),
                self.tabstop(),
            ),
        )
    }

    fn block_register(&self, ranges: &[(usize, usize)]) -> Register {
        let pieces: Vec<&str> = ranges
            .iter()
            .map(|&(a, b)| &self.buffer_state.text[a..b])
            .collect();
        Register { text: pieces.join("\n"), kind: Kind::Block }
    }

    /// The block taken out; `c` goes on to type onto every line.
    fn block_removed(
        &mut self,
        op: Operator,
        ranges: &[(usize, usize)],
        lines: (usize, usize),
        left: usize,
    ) -> Effect {
        let register = self.block_register(ranges);
        self.store(register, Took::Delete { one: false });
        let effect = self.block_edits(ranges, |_| String::new());
        let start = self.line_at(lines.0).unwrap_or(0);
        self.window.cursor = self.at_column(start, left);
        if op == Operator::Change {
            self.begin_block_insert(lines.0, lines.1, (left, left), false);
        } else {
            self.clamp();
        }
        effect
    }

    fn block_recased(
        &mut self,
        op: Operator,
        ranges: &[(usize, usize)],
        top_left: usize,
    ) -> Effect {
        let cased = |s: &str| {
            s.chars().map(|c| crate::operator::recase(op, c)).collect()
        };
        let effect = self.block_edits(ranges, cased);
        self.window.cursor = top_left;
        effect
    }

    /// `ranges` replaced by `with` of their text, bottom-up, as one
    /// revision.
    fn block_edits(
        &mut self,
        ranges: &[(usize, usize)],
        with: impl Fn(&str) -> String,
    ) -> Effect {
        let mut edits = Vec::new();
        // An empty range is a line short of the block: nothing to do.
        for &(from, to) in ranges.iter().rev().filter(|&&(a, b)| a < b) {
            let mut text = with(&self.buffer_state.text[from..to]);
            self.owed_eol(from, to - from, &mut text);
            self.buffer_state.text.replace_range(from..to, &text);
            let join = !edits.is_empty();
            edits.push(edited(from, to - from, text, join));
        }
        self.joining = true;
        Effect::Edits(edits)
    }

    /// `r` over the selection: every char but a newline becomes `c`.
    fn visual_replace(&mut self, c: char) -> Effect {
        let Mode::Visual(kind) = self.mode else { return Effect::Nothing };
        let replaced = move |s: &str| -> String {
            s.chars().map(|old| keep_newline(old, c)).collect()
        };
        let ranges = match kind {
            Visual::Block => self.block_ranges(),
            Visual::Line => {
                let (lo, hi, _) = self.selection(kind);
                alloc::vec![(self.line_start(lo), self.line_end(hi))]
            }
            Visual::Char => {
                let (lo, hi, _) = self.selection(kind);
                alloc::vec![(lo, hi)]
            }
        };
        let start = ranges.first().map_or(self.window.cursor, |r| r.0);
        self.leave_visual();
        let effect = self.block_edits(&ranges, replaced);
        self.window.cursor = start;
        self.clamp();
        self.joining = false;
        effect
    }

    /// `J` over the selected lines.
    fn visual_join(&mut self) -> Effect {
        let (lo, hi) = self.ends();
        let lines = self.position_of(hi).0 - self.position_of(lo).0 + 1;
        self.leave_visual();
        self.window.cursor = lo;
        let effect = self.join(lines.max(2));
        self.settle(&effect);
        effect
    }

    /// Both keys replace the selection. Only `p` keeps what it removed.
    fn visual_paste(&mut self, kind: Visual, lowercase: bool) -> Effect {
        let Some(register) = self.fetch() else {
            let continuation = self.continuing();
            let over = Some(kind);
            self.put = Some(Put { lowercase, count: 1, over, continuation });
            return Effect::Clipboard(continuation);
        };
        self.paste_over(kind, register, lowercase)
    }

    /// Undo returns to the start of this Visual command. Redo keeps
    /// that row through either neighbour of the inserted lines. A
    /// shorter put or a distant `gv` can leave it farther away.
    fn remember_put(&mut self, first: usize, last: usize, unchanged: bool) {
        let origin = self.window.visual_origin;
        let nearby = first.saturating_sub(1)..=last + 1;
        let redo_line =
            if nearby.contains(&origin.line) { origin.line } else { first };
        let start = self.line_at(origin.line).unwrap_or(0);
        let cell = self.cells(start, self.byte_at(origin));
        self.buffer_state.undone.put =
            Some(VisualPut { origin, cell, redo_line, unchanged });
    }

    /// `register` in place of the selection.
    pub(crate) fn paste_over(
        &mut self,
        kind: Visual,
        register: Register,
        remember: bool,
    ) -> Effect {
        if kind == Visual::Block {
            return self.paste_over_block(register, remember);
        }
        let (at, to, extent) = self.selection(kind);
        // Deleting whole lines can take a neighbouring separator. A
        // replacement keeps both boundaries, even at an unterminated end.
        let (end, kind) = if extent == Extent::Linewise {
            (self.line_end(to), Kind::Line)
        } else {
            (to, Kind::Char)
        };
        self.leave_visual();
        if remember {
            let text = self.buffer_state.text[at..end].into();
            self.store(Register { text, kind }, Took::Delete { one: false });
        }
        let lines = kind == Kind::Line;
        let Register { text, kind } = register;
        // A block register over chars goes in as its lines joined.
        let put = if !lines && kind == Kind::Line {
            alloc::format!("\n{text}\n")
        } else {
            text
        };
        let whole = at == 0 && end == self.buffer_state.text.len();
        let blank = lines && whole && kind == Kind::Line && put.is_empty();
        let first = self.pos_at(at).line;
        let last = first + put.matches('\n').count();
        let unchanged = !blank && self.buffer_state.text[at..end] == put;
        self.remember_put(first, last, unchanged);
        let below = put.starts_with('\n');
        let inline = kind == Kind::Char && first == last && !put.is_empty();
        let after = at + put.len();
        let effect = if blank {
            self.leave_blank_line()
        } else {
            self.replace(at, end - at, put)
        };
        if lines {
            self.begin(at);
            return effect;
        }
        self.window.cursor = if inline {
            self.prev_char(after)
        } else {
            at + usize::from(below)
        };
        self.clamp();
        effect
    }

    /// A charwise register goes onto every line of the block, a
    /// linewise one after its last line, a block where the block was.
    fn paste_over_block(
        &mut self,
        register: Register,
        remember: bool,
    ) -> Effect {
        let ranges = self.block_ranges();
        let (lines, (left, _)) = self.corners();
        let pieces = ranges.iter().map(|&(a, b)| &self.buffer_state.text[a..b]);
        let unchanged = match register.kind {
            Kind::Line => false,
            Kind::Block => pieces.eq(register.text.split('\n')),
            Kind::Char => pieces
                .filter(|piece| !piece.is_empty())
                .all(|piece| piece == register.text),
        };
        self.remember_put(lines.0, lines.1, unchanged);
        self.leave_visual();
        if remember {
            let taken = self.block_register(&ranges);
            self.store(taken, Took::Delete { one: false });
        }
        let Register { text, kind } = register;
        let mut edits = Vec::new();
        let start = self.line_at(lines.0).unwrap_or(0);
        if kind == Kind::Char {
            let effect = self.block_edits(&ranges, |_| text.clone());
            self.window.cursor =
                self.at_column(start, block_put_column(left, &text));
            self.joining = false;
            return effect;
        }
        // Where each row's selection began, before the removal; a short
        // row has none and takes the first row's screen cell.
        let starts: Vec<_> = ranges
            .iter()
            .map(|&(from, _)| {
                (from < self.line_end(from))
                    .then(|| from - self.line_start(from))
            })
            .collect();
        crate::collect(
            &mut edits,
            self.block_edits(&ranges, |_| String::new()),
        );
        let line = if kind == Kind::Line { lines.1 } else { lines.0 };
        self.window.cursor =
            self.at_column(self.line_at(line).unwrap_or(start), left);
        let put = if kind == Kind::Line {
            self.paste_lines(true, 1, &text)
        } else {
            self.paste_block_at(false, 1, &text, &starts)
        };
        crate::collect(&mut edits, put);
        for (i, edit) in edits.iter_mut().enumerate() {
            edit.join = i > 0;
        }
        Effect::Edits(edits)
    }

    /// `I` or `A` on a block: insert mode on the first line, the
    /// typing copied onto the others at Esc.
    fn block_insert(&mut self, append: bool) -> Effect {
        let ((top, bottom), (left, right)) = self.corners();
        let column = if append { right + 1 } else { left };
        let to_end = append && self.window.to_end;
        self.leave_visual();
        self.begin_block_insert(top, bottom, (column, left), to_end);
        Effect::Moved
    }

    /// Insert mode at `column` on line `first`, the block's `left`
    /// column being where the cursor ends.
    fn begin_block_insert(
        &mut self,
        first: usize,
        last: usize,
        (column, left): (usize, usize),
        to_end: bool,
    ) {
        let start = self.line_at(first).unwrap_or(0);
        let from = if to_end {
            self.line_end(start)
        } else {
            self.at_column(start, column)
        };
        self.window.cursor = from;
        self.mode = Mode::Insert;
        self.indent = 0;
        self.window.block =
            Some(BlockInsert { first, last, column, left, to_end, from });
    }

    /// Esc after a block insert: what was typed on the first line,
    /// onto every other line of the block, as part of the revision;
    /// the cursor at the block's top-left, as nvim leaves it.
    pub(crate) fn finish_block(&mut self, block: BlockInsert) -> Effect {
        let typed = self
            .buffer_state
            .text
            .get(block.from..self.window.cursor)
            .map(String::from)
            .filter(|t| !t.is_empty() && !t.contains('\n'));
        let top = self.line_at(block.first).unwrap_or(0);
        self.window.cursor = self.at_column(top, block.left);
        let Some(typed) = typed else { return Effect::Moved };
        let columns: Vec<usize> = (block.first + 1..=block.last)
            .rev()
            .filter_map(|line| self.block_column(line, block))
            .collect();
        let mut edits = Vec::new();
        for at in columns {
            self.buffer_state.text.insert_str(at, &typed);
            edits.push(edited(at, 0, typed.clone(), true));
        }
        if edits.is_empty() { Effect::Moved } else { Effect::Edits(edits) }
    }

    /// Where the block's column falls on `line`, if the line reaches
    /// it.
    fn block_column(&self, line: usize, block: BlockInsert) -> Option<usize> {
        let start = self.line_at(line)?;
        let end = self.line_end(start);
        if block.to_end {
            return Some(end);
        }
        let chars = self.buffer_state.text[start..end].chars().count();
        (chars >= block.column).then(|| self.at_column(start, block.column))
    }

    /// What is selected, as byte spans of the text, `to` exclusive and
    /// one past a line's end where its newline belongs to the
    /// selection. Charwise and linewise are one span; a block is one
    /// per line, of the lines `top` and `height` show.
    pub(crate) fn selection_spans(
        &self,
        kind: Visual,
        top: usize,
        height: usize,
    ) -> Vec<(usize, usize)> {
        let (lo, hi) = self.ends();
        match kind {
            Visual::Char => {
                alloc::vec![(lo, self.forward_char(hi))]
            }
            Visual::Line => {
                alloc::vec![(self.line_start(lo), self.line_end(hi) + 1)]
            }
            Visual::Block => self.block_spans(top, height),
        }
    }

    /// A block's span on each line shown: its columns, or through the
    /// line's newline after `$`.
    fn block_spans(&self, top: usize, height: usize) -> Vec<(usize, usize)> {
        let ((first, last), (left, right)) = self.corners();
        let rows = first.max(top)
            ..=last.min(top.saturating_add(height.saturating_sub(1)));
        rows.filter_map(|line| self.line_at(line))
            .map(|start| {
                let (from, to) = self.block_range(start, left, right);
                (from, to + usize::from(self.window.to_end))
            })
            .collect()
    }
}

/// `r`'s char for one of the selection's: newlines stay.
const fn keep_newline(old: char, c: char) -> char {
    if old == '\n' { old } else { c }
}

/// A single run of characters leaves the cursor on its last one.
fn block_put_column(left: usize, text: &str) -> usize {
    if text.contains('\n') {
        left
    } else {
        left + text.chars().count().saturating_sub(1)
    }
}
