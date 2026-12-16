//! Block puts: a register's rows placed on consecutive lines by
//! screen cell, or where each row of a replaced block began.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Effect, Vim, edited};

impl Vim {
    /// The first row sets the byte for the cursor and the screen
    /// cell for all later pieces. A count repeats each piece.
    pub(crate) fn paste_block(
        &mut self,
        after: bool,
        n: usize,
        text: &str,
    ) -> Effect {
        self.paste_block_at(after, n, text, &[])
    }

    /// `paste_block`, row `i` of it going `starts[i]` bytes into its
    /// line when given: replacing a block puts each piece where that
    /// row's selection began. Other rows align to the first one's cell.
    pub(crate) fn paste_block_at(
        &mut self,
        after: bool,
        n: usize,
        text: &str,
        starts: &[Option<usize>],
    ) -> Effect {
        let pieces: Vec<_> = text.split('\n').map(|p| p.repeat(n)).collect();
        let width = pieces.iter().map(|p| p.chars().count()).max().unwrap_or(0);
        let first = if after { self.append_at() } else { self.window.cursor };
        let line = self.position().0;
        let cell = self.cells(self.line_start(first), first);
        let mut edits = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            let by = starts.get(i).copied().flatten();
            let exact = (i == 0)
                .then_some(first)
                .or_else(|| self.row_start(line + i, by));
            let (at, len, text) =
                self.block_piece(line + i, cell, exact, piece, width);
            self.buffer_state.text.replace_range(at..at + len, &text);
            edits.push(edited(at, len, text, i > 0));
        }
        self.window.cursor = first;
        self.joining = false;
        Effect::Edits(edits)
    }

    /// The byte `by` bytes into line `line`, if the selection had one.
    fn row_start(&self, line: usize, by: Option<usize>) -> Option<usize> {
        Some(self.line_at(line)? + by?)
    }

    /// At a cell inside a wide character, pad before it. Only a tab
    /// can split around the piece, retaining its width in spaces.
    fn block_piece(
        &self,
        line: usize,
        cell: usize,
        exact: Option<usize>,
        piece: &str,
        width: usize,
    ) -> (usize, usize, String) {
        let Some(start) = self.line_at(line) else {
            return self.appended(cell, piece);
        };
        let at = exact.unwrap_or_else(|| self.at_screen_column(start, cell));
        let gap = if exact.is_some() {
            0
        } else {
            cell.saturating_sub(self.cells(start, at))
        };
        let split = gap != 0 && self.char_at(at) == Some('\t');
        let tail = if split {
            crate::motion::next_cell(cell, '\t', self.tabstop()) - cell
        } else {
            0
        };
        let end = self.line_end(start);
        let fill = if at < end { width - piece.chars().count() } else { 0 };
        let (pad, rest) = (" ".repeat(gap), " ".repeat(fill + tail));
        (at, usize::from(split), alloc::format!("{pad}{piece}{rest}"))
    }

    fn appended(&self, cell: usize, piece: &str) -> (usize, usize, String) {
        let pad = " ".repeat(cell);
        let ends = self.buffer_state.text.ends_with('\n');
        let (before, after) = if ends { ("", "\n") } else { ("\n", "") };
        let text = alloc::format!("{before}{pad}{piece}{after}");
        (self.buffer_state.text.len(), 0, text)
    }
}
