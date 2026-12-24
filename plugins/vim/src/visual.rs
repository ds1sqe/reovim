//! Visual modes: a selection the operators take as their span, drawn
//! before the operator comes. `v` by chars, `V` by lines, Ctrl-V by
//! a block of columns.

pub mod again;
mod block;
mod capital;
mod lines;
mod object;
pub use block::BlockInsert;
pub use lines::{BETWEEN_LINES, Run};

use alloc::string::String;
use alloc::vec::Vec;

use crate::macros::Made;
use crate::operator::{Extent, Operator, Span, Took};
use crate::tree::Answer;
use crate::{
    Effect, Key, Kind, Mode, Motion, Pos, Put, Register, SELECTION, Vim,
    VisualPut, span, window,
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
                self.repeat.made = Made::Keys;
                Effect::Moved
            }
        }
    }

    /// The starting position survives `o`, text objects and changes
    /// of Visual mode, all of which can move the selection's ends.
    /// Only the keys that start one can be typed again.
    pub(super) fn start_visual(&mut self, kind: Visual, at: usize) {
        self.window.visual_origin = self.pos_at(at);
        self.window.anchor = at;
        self.mode = Mode::Visual(kind);
        self.repeat.made = Made::Size;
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

    /// `gv`, and an operator waiting for it over the same selection.
    pub(crate) fn operate_again(&mut self, n: usize) -> Effect {
        let operator = self.pending.operator.take();
        let effect = self.reselect();
        // `dgv` is a command of its own, and typed again as one.
        if operator.is_some() {
            self.repeat.made = Made::Keys;
        }
        match (operator, self.mode) {
            (Some((op, first)), Mode::Visual(kind)) => {
                let times = first.max(1).saturating_mul(n);
                let effect = self.visual_operate(kind, op, times);
                self.settle(&effect);
                effect
            }
            _ => effect,
        }
    }

    /// `gv`: the last selection again, its ends read from `<` and
    /// `>`, wherever an edit since has moved them, and its want back
    /// with them, as nvim's `nv_gv_cmd` restores `vi_curswant`: a `$`
    /// selection reaches every line's end again. In a selection, that
    /// one is the last from then on.
    pub(crate) fn reselect(&mut self) -> Effect {
        let Some(last) = self.buffer_state.last_visual else {
            return self.declined();
        };
        let (Some(&lo), Some(&hi)) = (
            self.buffer_state.marks.local.get(&'<'),
            self.buffer_state.marks.local.get(&'>'),
        ) else {
            return self.declined();
        };
        let (lo, hi) = (self.byte_at(lo), self.byte_at(hi));
        let (anchor, cursor) = if last.backward { (hi, lo) } else { (lo, hi) };
        let mut at = self.window.cursor;
        if matches!(self.mode, Mode::Visual(_)) {
            at = self.byte_at(self.window.visual_origin);
            self.leave_visual();
        }
        self.start_visual(last.kind, at);
        self.window.anchor = anchor.min(self.bound());
        self.window.cursor = cursor.min(self.bound());
        self.window.want = last.want;
        self.keep_want = true;
        Effect::Moved
    }

    /// After a put over a selection, that is what `gv` selects.
    pub(crate) fn select_put(&mut self, (first, last): (Pos, Pos)) {
        self.buffer_state.marks.local.insert('<', first);
        self.buffer_state.marks.local.insert('>', last);
        if let Some(last) = &mut self.buffer_state.last_visual {
            last.backward = false;
        }
    }

    /// One key in visual mode `kind`, on `.`'s record.
    pub(crate) fn selecting(&mut self, kind: Visual, key: Key) -> Effect {
        if self.pending.key.is_none() && self.pending.count == 0 {
            self.repeat.selected = self.repeat.record.len().saturating_sub(1);
        }
        self.repeat.register = self.pending.register;
        self.refusable(|vim| vim.visual(kind, key))
    }

    /// `run` a Visual command. One that is refused is no part of what
    /// `.` types again.
    pub(crate) fn refusable(
        &mut self,
        run: impl FnOnce(&mut Self) -> Effect,
    ) -> Effect {
        let rang = core::mem::take(&mut self.bell);
        let effect = run(self);
        if self.bell && effect == Effect::Nothing {
            self.repeat.record.truncate(self.repeat.selected);
        }
        self.bell |= rang;
        effect
    }

    /// One key in visual mode `kind`.
    pub(crate) fn visual(&mut self, kind: Visual, key: Key) -> Effect {
        if self.digit(key) {
            return Effect::Nothing;
        }
        let count = core::mem::take(&mut self.pending.count);
        let n = count.max(1);
        if let Some(first) = self.pending.key.take() {
            return self.visual_second(kind, first, key, count);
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
                | '\'' | '`' | 'z' | 'm' | '@' | '[' | ']' | 'Z'),
            ) => self.wait(first, count),
            Key::Ctrl('\\') => self.wait('\\', count),
            Key::Char('q') => self.visual_q(count),
            Key::Esc | Key::Ctrl('c') => self.leave_visual(),
            Key::Char('v') => self.enter_visual(Visual::Char),
            Key::Char('V') => self.enter_visual(Visual::Line),
            Key::Ctrl('v') => self.enter_visual(Visual::Block),
            Key::Char('o') => self.swap_ends(false),
            Key::Char('O') => self.swap_ends(kind == Visual::Block),
            Key::Char('d' | 'x') | Key::Delete => {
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
            Key::Char(c @ ('C' | 'D' | 'R' | 'S' | 'X' | 'Y')) => {
                self.capital(kind, c)
            }
            Key::Char('J') => self.visual_join(true),
            Key::Char(c @ ('p' | 'P')) => {
                self.visual_paste(kind, c == 'p', n, false)
            }
            Key::Char('I' | 'A') => self.visual_insert(kind, key, n),
            Key::Char(c @ ('/' | '?' | ':')) => self.prompt(c, count),
            _ => self.unknown(),
        }
    }

    fn visual_second(
        &mut self,
        kind: Visual,
        first: char,
        key: Key,
        count: usize,
    ) -> Effect {
        if first == '\u{17}' {
            return self.window_second(key, count);
        }
        if let Some(effect) = self.shared_second(first, key, count) {
            return effect;
        }
        let n = count.max(1);
        match (first, key) {
            ('r', Key::Char(c)) => return self.visual_replace(c),
            ('"', Key::Char(name)) => return self.named(name, count),
            ('g', Key::Char(c @ ('u' | 'U' | '~' | '?' | 'J' | 'v'))) => {
                return self.visual_g(kind, c);
            }
            ('g', Key::Char(c @ ('p' | 'P'))) => {
                return self.visual_paste(kind, c == 'p', n, true);
            }
            ('m' | 'q' | '@', Key::Char(name @ ('a'..='z' | 'A'..='Z')))
            | ('@', Key::Char(name @ ('@' | ':'))) => {
                return self.beside_selection(first, name, n);
            }
            // As nvim, they only go to where Normal mode would insert.
            ('g', Key::Char('I')) => {
                return self.visual_motion(Motion::LineStart, n);
            }
            ('g', Key::Char('i'))
                if !self.buffer_state.marks.local.contains_key(&'^') =>
            {
                self.given_up();
                return Effect::Nothing;
            }
            ('g', Key::Char('i')) => {
                let last = Motion::Mark { name: '^', exact: true };
                return self.visual_motion(last, n);
            }
            ('\\', Key::Ctrl('n' | 'g')) => {
                return self.leave_visual();
            }
            ('i' | 'a', Key::Char(object)) => {
                return self.extend(first == 'i', object, n);
            }
            _ => {}
        }
        if matches!(first, '\'' | '`') {
            // As nvim, kept when it was not set: it may be by then.
            self.repeat.selected = self.repeat.record.len();
        }
        let motion = self.pair(first, key, count);
        match motion {
            Some(motion) => self.visual_motion(motion, n),
            None if crate::macros::is_quiet(first, key) => {
                self.given_up();
                Effect::Nothing
            }
            None => self.unknown(),
        }
    }

    /// A motion moves the cursor end of the selection.
    pub(crate) fn visual_motion(&mut self, motion: Motion, n: usize) -> Effect {
        if let Motion::Star { forward } = motion {
            return self.star_selected(forward, n);
        }
        if matches!(motion, Motion::SearchAgain { .. }) {
            // As nvim, kept when it finds nothing, as a mark is.
            self.repeat.selected = self.repeat.record.len();
        }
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
        let effect = self.move_by(motion, n);
        if matches!(motion, Motion::Back { .. }) && effect != Effect::Nothing {
            // As nvim, `.` does not type `<BS>` again, as it does `h`.
            self.repeat.made = Made::Scroll;
        }
        effect
    }

    /// `iw`, `a(` and the like: the object under the cursor, or beside
    /// or around what is selected, joins the selection.
    pub(crate) fn extend(
        &mut self,
        inner: bool,
        kind: char,
        n: usize,
    ) -> Effect {
        if let Some(effect) = self.tree_wanting(inner, kind, n, true) {
            return effect;
        }
        if kind == 'p' {
            return self.extend_paragraph(inner, n);
        }
        if let Answer::Ready(Some(span)) = self.tree_answer {
            return self.extend_node(span);
        }
        if matches!(kind, 'w' | 'W') {
            return self.extend_words(inner, kind == 'W', n);
        }
        let ends = match kind {
            '"' | '\'' | '`' => self.quotes_selected(inner, kind, n),
            '(' | ')' | 'b' => self.block_selected(inner, (b'(', b')'), n),
            '[' | ']' => self.block_selected(inner, (b'[', b']'), n),
            '{' | '}' | 'B' => self.block_selected(inner, (b'{', b'}'), n),
            '<' | '>' => self.block_selected(inner, (b'<', b'>'), n),
            _ => None,
        };
        let Some((anchor, cursor)) = ends else { return self.objectless() };
        // As nvim, a quote or a bracket is chars, whatever was selected.
        self.mode = Mode::Visual(Visual::Char);
        (self.window.anchor, self.window.cursor) = (anchor, cursor);
        Effect::Moved
    }

    /// As nvim, no object there still sets the wanted column.
    const fn objectless(&mut self) -> Effect {
        self.ring();
        Effect::Nothing
    }

    /// The syntax node at `span` joins the selection.
    fn extend_node(&mut self, (from, to, extent): Span) -> Effect {
        let (lo, hi) = self.ends();
        let (last, kind) = if extent == Extent::Linewise {
            // Whole lines leave the cursor at the last line's start.
            (self.line_start(to), Visual::Line)
        } else if to > from {
            (self.prev_char(to), Visual::Char)
        } else {
            return self.objectless();
        };
        self.mode = Mode::Visual(kind);
        self.window.anchor = if lo == hi { from } else { lo.min(from) };
        self.window.cursor = if lo == hi { last } else { hi.max(last) };
        Effect::Moved
    }

    /// `ip` and `ap`, as nvim's `current_par` takes them: on one line
    /// the paragraph there, in whole lines. A selection of more lines
    /// grows past its cursor instead, and so does a `V` already on its
    /// paragraph's first line, which would else never grow.
    fn extend_paragraph(&mut self, inner: bool, n: usize) -> Effect {
        let anchor = self.line_start(self.window.anchor);
        let here = self.line_start(self.window.cursor);
        if here != anchor {
            return self.past_paragraphs(here < anchor, inner, n);
        }
        let Some((from, to, _)) = self.paragraph_object(inner, n) else {
            return self.objectless();
        };
        if self.mode == Mode::Visual(Visual::Line) && from == here {
            return self.past_paragraphs(false, inner, n);
        }
        self.mode = Mode::Visual(Visual::Line);
        // On its own line the anchor's column stands: `v` may follow.
        if from != here {
            self.window.anchor = from;
        }
        self.window.cursor = self.line_start(to);
        Effect::Moved
    }

    /// The selection's cursor past `n` paragraphs, up or down, its
    /// anchor and its kind as they are. It goes as far as there are
    /// lines, and rings when they were too few; the second run of the
    /// last `ap` may be missing.
    fn past_paragraphs(&mut self, up: bool, inner: bool, n: usize) -> Effect {
        let runs = if inner { n } else { n.saturating_mul(2) };
        let (line, left) = self.past_runs(self.position().0, up, runs);
        let Some(at) = self.line_at(line) else { return Effect::Nothing };
        if at == self.window.cursor {
            return self.objectless();
        }
        if left > usize::from(!inner) {
            self.ring();
        }
        self.window.cursor = at;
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
    pub(crate) fn selection(&self, kind: Visual) -> Span {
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
            return self.block_start();
        }
        self.selection(kind).0
    }

    /// An operator over the selection, `n` being its count, which
    /// only a shift uses: `3>` shifts three times.
    pub(crate) fn visual_operate(
        &mut self,
        kind: Visual,
        op: Operator,
        n: usize,
    ) -> Effect {
        if kind == Visual::Block {
            return self.block_operate(op, n);
        }
        let span = self.selection(kind);
        // The lines the two ends are on: a newline taken at the end
        // of the last one does not reach the line after it.
        let (lo, hi) = self.ends();
        self.take_visual();
        match op {
            Operator::ShiftRight | Operator::ShiftLeft => {
                self.shifted(lo, hi, op == Operator::ShiftRight, n)
            }
            _ => self.apply_visual(op, span),
        }
    }

    /// `op` over `span`, which was selected.
    fn apply_visual(&mut self, op: Operator, span: Span) -> Effect {
        let at = self.window.cursor;
        let up = at < self.line_start(self.window.anchor);
        let effect = self.apply(op, span, false);
        // As nvim, lines selected upwards keep the cursor's column.
        let stays = !matches!(op, Operator::Delete | Operator::Change);
        if up && stays && span.2 == Extent::Linewise {
            self.window.cursor = at;
        }
        if op == Operator::Yank { effect } else { changing(effect) }
    }

    /// Ends the selection with the cursor where an operator that takes
    /// whole lines leaves it, and answers the ends it had.
    pub(crate) fn left_lines(&mut self, kind: Visual) -> (usize, usize) {
        let (low, high) = self.ends();
        let start = match kind {
            // As nvim, lines selected upwards keep the cursor's column.
            Visual::Line if self.line_end(low) >= self.window.anchor => {
                self.line_start(low)
            }
            Visual::Char | Visual::Line => low,
            Visual::Block => self.block_start(),
        };
        self.leave_visual();
        self.window.cursor = start;
        // Wanted from here, also where no cursor stays after a line's end.
        self.window.want = self.wanted();
        self.clamp();
        (self.fold_byte(low), high)
    }

    /// The selection's byte ends, low then high.
    fn ends(&self) -> (usize, usize) {
        (
            self.window.anchor.min(self.window.cursor),
            self.window.anchor.max(self.window.cursor),
        )
    }

    /// `r` over the selection: every char but a newline becomes `c`.
    fn visual_replace(&mut self, c: char) -> Effect {
        let Mode::Visual(kind) = self.mode else { return Effect::Nothing };
        if kind == Visual::Block {
            return self.block_replace(c);
        }
        let (start, end, extent) = self.selection(kind);
        let end =
            if extent == Extent::Linewise { self.line_end(end) } else { end };
        self.take_visual();
        let text = self.buffer_state.text[start..end]
            .chars()
            .filter(|old| !reovim_client_api::combining(*old))
            .map(|old| keep_newline(old, c))
            .collect();
        self.joining = false;
        let effect = if start == end {
            Effect::Edits(Vec::new())
        } else {
            self.edit(start, end - start, text)
        };
        self.buffer_state.marks.in_place = start != end;
        self.window.cursor = start;
        self.clamp();
        self.joining = false;
        effect
    }

    /// `J` over the selected lines, or `gJ`, which is not `spaced`.
    fn visual_join(&mut self, spaced: bool) -> Effect {
        let (lo, hi) = self.ends();
        let lines = self.position_of(hi).0 - self.position_of(lo).0 + 1;
        self.take_visual();
        self.window.cursor = lo;
        changing(self.join(lines.max(2), spaced))
    }

    /// The keys replace the selection. Only `P` alone does not keep what it
    /// removed.
    fn visual_paste(
        &mut self,
        kind: Visual,
        lowercase: bool,
        n: usize,
        past: bool,
    ) -> Effect {
        // As nvim, `.` then puts as in Normal mode.
        if self.repeat.made == Made::Scroll {
            self.repeat.made = Made::Keys;
            self.reselected_by("");
        }
        // As nvim, a register that was never filled leaves no line.
        if kind == Visual::Line && self.is_unfilled() {
            self.pending.register = (!lowercase && !past).then_some('_');
            return self.visual_operate(kind, Operator::Delete, 1);
        }
        let over = Some(kind);
        let mut put = Put {
            lowercase,
            count: n,
            past,
            over,
            typed: false,
            continuation: 0,
        };
        let Some(register) = self.fetch() else {
            put.continuation = self.continuing();
            self.put = Some(put);
            return Effect::Clipboard(put.continuation);
        };
        self.put_over(kind, register, put)
    }

    /// Undo returns to the start of this Visual command. A redo does
    /// too from beside the lines put, `first` to `last`, but a shorter
    /// put or a distant `gv` can leave that farther away.
    const fn remember_put(
        &mut self,
        first: usize,
        last: usize,
        unchanged: bool,
    ) {
        let origin = self.window.visual_origin;
        let lines = (first, last);
        let ends = (origin, origin);
        self.buffer_state.undone.put = Some(VisualPut {
            origin,
            lines,
            back: None,
            unchanged,
            goes_on: false,
            ends,
        });
    }

    /// `put` is what the selection gave way to.
    pub(super) fn put_ended(&mut self, put: &Effect) {
        let ends = self.batch_span(crate::effect_edits(put), false);
        if let Some(ends) = ends {
            self.put_spans(ends);
        }
    }

    pub(super) const fn put_spans(&mut self, ends: (Pos, Pos)) {
        if let Some(put) = &mut self.buffer_state.undone.put {
            put.ends = ends;
        }
    }

    /// `register`, `n` times, in place of the selection.
    pub(crate) fn paste_over(
        &mut self,
        kind: Visual,
        register: Register,
        put: Put,
    ) -> Effect {
        let n = put.count;
        if !self.room(register.size(n, kind), n) {
            self.take_visual();
            return Effect::Moved;
        }
        let register = register.times(n, kind);
        if kind == Visual::Block {
            return self.paste_over_block(register, put);
        }
        let (at, to, extent) = self.selection(kind);
        // Deleting whole lines can take a neighbouring separator. A
        // replacement keeps both boundaries, even at an unterminated end.
        let (end, kind) = if extent == Extent::Linewise {
            (self.line_end(to), Kind::Line)
        } else {
            (to, Kind::Char)
        };
        self.take_visual();
        if put.remembers() {
            let text = self.buffer_state.text[at..end].into();
            self.store(Register { text, kind }, Took::Delete { one: false });
        }
        let lines = kind == Kind::Line;
        let Register { text, kind } = register;
        if let (false, Kind::Block(width)) = (lines, kind) {
            let line = self.pos_at(at).line;
            self.remember_put(line, line, false);
            let removed = self.replace(at, end - at, String::new());
            self.window.cursor = at;
            return self.block_in_place(removed, &text, width, n);
        }
        let put = if !lines && kind == Kind::Line {
            alloc::format!("\n{text}\n")
        } else {
            text
        };
        let whole = at == 0 && end == self.buffer_state.text.len();
        let blank = lines && whole && kind == Kind::Line && put.is_empty();
        let first = self.pos_at(at).line;
        // What is left of the last line, below whole lines put, is not
        // one of them.
        let left = usize::from(!lines && kind == Kind::Line);
        let last = first + put.matches('\n').count() - left;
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
        self.put_ended(&effect);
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

    /// What is selected, as byte spans of the text, `to` exclusive and
    /// one past a line's end where its newline belongs to the
    /// selection. Charwise and linewise are one span; a block is one
    /// per line, of the lines `top` and `height` show.
    pub(crate) fn selection_spans(
        &self,
        top: usize,
        height: usize,
    ) -> Vec<window::Span> {
        // A search preview keeps the selection it started in.
        let mode = match self.mode {
            Mode::Command if self.preview.is_some() => self.prompt.before,
            mode => mode,
        };
        let Mode::Visual(kind) = mode else { return Vec::new() };
        let (lo, hi) = self.ends();
        let selected = match kind {
            Visual::Char => (lo, self.forward_char(hi)),
            Visual::Line => (self.line_start(lo), self.line_end(hi) + 1),
            Visual::Block => return self.block_spans(top, height),
        };
        alloc::vec![span(SELECTION)(selected)]
    }
}

/// `r`'s char for one of the selection's: newlines stay.
const fn keep_newline(old: char, c: char) -> char {
    if old == '\n' { old } else { c }
}

/// What an operator on a selection answers: a change for `.` even when
/// it found nothing to change, as in nvim.
fn changing(effect: Effect) -> Effect {
    match effect {
        Effect::Nothing | Effect::Moved => Effect::Edits(Vec::new()),
        effect => effect,
    }
}
