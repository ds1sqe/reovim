//! Block puts align successive register rows to the first insertion cell.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::combining;

use crate::motion::next_cell;
use crate::{Effect, Vim, edited};

impl Vim {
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
        let mut next = Some(start);
        let mut edits = Vec::new();
        for (i, piece) in text.split('\n').enumerate() {
            let (at, len, text) = self.block_piece(next, cell, piece, width, n);
            self.buffer_state.text.replace_range(at..at + len, &text);
            let end = self.line_end(at + text.len());
            next = (end < self.bound()).then_some(end + 1);
            edits.push(edited(at, len, text, i > 0));
        }
        self.window.cursor = crate::counted(edits[0].at);
        self.clamp();
        self.joining = false;
        Effect::Edits(edits)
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
