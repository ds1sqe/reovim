//! Block puts align successive register rows to the first insertion cell.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::combining;

use crate::motion::next_cell;
use crate::{Effect, Kind, Put, Register, Vim, counted, edited, effect_edits};

impl Vim {
    /// `p` after the cursor or `P` before it, `n` times; a linewise
    /// register goes on lines of its own. `past` is `gp` and `gP`.
    pub(crate) fn paste(
        &mut self,
        lowercase: bool,
        count: usize,
        past: bool,
    ) -> Effect {
        if self.pending.register.take_if(|name| *name == '_').is_some() {
            // As nvim, nothing is put and nothing refused.
            let effect = self.nothing_changed();
            self.settle(&effect);
            return effect;
        }
        if self.is_unfilled() {
            self.pending.register = None;
            // As nvim, `.` tries the same put again.
            let effect = self.nothing_changed();
            self.settle(&effect);
            return self.declined();
        }
        let register = self.fetch();
        let continuation = register.is_none().then(|| self.continuing());
        let put = Put {
            lowercase,
            count,
            past,
            over: None,
            continuation: continuation.unwrap_or(0),
        };
        if let Some(register) = register {
            return self.paste_register(register, put);
        }
        self.put = Some(put);
        Effect::Clipboard(put.continuation)
    }

    /// `gp` and `gP`, which no operator takes.
    pub(crate) fn paste_past(&mut self, after: bool, n: usize) -> Effect {
        if self.pending.operator.take().is_some() {
            return self.declined();
        }
        let effect = self.paste(after, n, true);
        self.settle(&effect);
        effect
    }

    pub(crate) fn paste_register(
        &mut self,
        register: Register,
        put: Put,
    ) -> Effect {
        let Register { text, kind } = register;
        let (after, n) = (put.lowercase, put.count);
        let effect = match kind {
            // An empty linewise register holds one blank line.
            Kind::Line => self.paste_lines(after, n, &text),
            Kind::Char | Kind::Block(0) if text.is_empty() => {
                let effect = self.nothing_changed();
                self.settle(&effect);
                Effect::Nothing
            }
            Kind::Block(width) => self.paste_block(after, n, &text, width),
            Kind::Char => self.paste_chars(after, n, &text),
        };
        let last = effect_edits(&effect).last().filter(|_| put.past);
        let Some(last) = last else { return effect };
        let end = counted(last.at) + last.text.len();
        let at = end.min(self.bound());
        let lines = kind == Kind::Line;
        self.window.cursor = if lines { self.line_start(at) } else { at };
        self.clamp();
        effect
    }

    pub(crate) fn paste_block(
        &mut self,
        after: bool,
        n: usize,
        text: &str,
        width: usize,
    ) -> Effect {
        // A supplied block with no width has only its lines to go by.
        let width = if width == 0 {
            text.split('\n').map(|p| self.block_cells(p)).max().unwrap_or(0)
        } else {
            width
        };
        let first = if after { self.append_at() } else { self.window.cursor };
        let start = self.line_start(first);
        let cell = self.block_cells(&self.buffer_state.text[start..first]);
        if !self.room(self.block_size((start, cell), text, width, n), n) {
            return Effect::Moved;
        }
        let mut next = Some(start);
        let mut edits = Vec::new();
        for (i, piece) in text.split('\n').enumerate() {
            let (at, len, text) = self.block_piece(next, cell, piece, width, n);
            self.swap(at, len, &text);
            let end = self.line_end(at + text.len());
            next = (end < self.bound()).then_some(end + 1);
            edits.push(edited(at, len, text, i > 0));
        }
        self.window.cursor = counted(edits[0].at);
        self.clamp();
        self.joining = false;
        Effect::Edits(edits)
    }

    /// The bytes a block put at `cell` of the line `start` puts in.
    fn block_size(
        &self,
        (start, cell): (usize, usize),
        text: &str,
        width: usize,
        n: usize,
    ) -> usize {
        let mut next = Some(start);
        let mut size = 0_usize;
        for piece in text.split('\n') {
            let fill = width.saturating_sub(self.piece_cells(piece));
            let place = next.map(|start| self.block_insertion(start, cell));
            let blanks = place.map_or(cell, |(_, gap, tail)| gap + tail);
            let after = place.and_then(|(at, ..)| self.char_at(at));
            let more = after.is_some_and(|c| c != '\n');
            let copies = piece.len().saturating_mul(n);
            let fills = fill.saturating_mul(n - usize::from(!more));
            size = size
                .saturating_add(blanks)
                .saturating_add(copies)
                .saturating_add(fills);
            let end = next.map(|start| self.line_end(start));
            next = end.filter(|&end| end < self.bound()).map(|end| end + 1);
        }
        size
    }

    fn block_piece(
        &self,
        start: Option<usize>,
        cell: usize,
        piece: &str,
        width: usize,
        n: usize,
    ) -> (usize, usize, String) {
        let fill = width.saturating_sub(self.piece_cells(piece));
        let Some(start) = start else {
            return self.appended(cell, &repeated(piece, n, fill, false));
        };
        let (at, gap, tail) = self.block_insertion(start, cell);
        let more = self.char_at(at).is_some_and(|c| c != '\n');
        let text = repeated(piece, n, fill, more);
        let (pad, rest) = (" ".repeat(gap), " ".repeat(tail));
        (at, usize::from(tail > 0), alloc::format!("{pad}{text}{rest}"))
    }

    /// A piece's cells away from any column: Neovim counts each tab as
    /// a full stop here, and its padding follows from that.
    fn piece_cells(&self, piece: &str) -> usize {
        let stop = self.tabstop();
        let bases = piece.chars().filter(|c| !combining(*c));
        bases.map(|c| next_cell(0, c, stop)).sum()
    }

    fn appended(&self, cell: usize, piece: &str) -> (usize, usize, String) {
        let pad = " ".repeat(cell);
        let ends = self.buffer_state.text.ends_with('\n');
        let (before, after) = if ends { ("", "\n") } else { ("\n", "") };
        let text = alloc::format!("{before}{pad}{piece}{after}");
        (self.buffer_state.text.len(), 0, text)
    }
}

/// Fill a short row between copies and before existing text. No trailing
/// spaces are needed past the line's final copy.
fn repeated(piece: &str, n: usize, fill: usize, more: bool) -> String {
    if fill == 0 || n == 1 && !more {
        return piece.repeat(n);
    }
    let padded = alloc::format!("{piece}{}", " ".repeat(fill));
    if more {
        return padded.repeat(n);
    }
    let mut text = padded.repeat(n.saturating_sub(1));
    text.push_str(piece);
    text
}
