//! One row of the screen and the cells it shows.

use super::cells::{Line, Place};
use super::{Glyph, Origin};
use alloc::rc::Rc;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowEnd {
    Wrap,
    // The text ends here but its line-break marker starts the next row.
    BeforeMarker,
    Last,
}

/// How many cells of a row stand between two places it remembers.
pub(super) const MARKED: usize = 4096;

/// The cells a row shows of its line: so many from a place on.
#[derive(Clone, Debug)]
pub(super) struct Piece {
    pub line: Rc<Line>,
    pub start: Place,
    pub count: usize,
    pub width: usize,
    /// The places after each so many cells: a look at a cell far into a
    /// long line starts at the one before it.
    pub marks: Vec<Place>,
}

impl Piece {
    /// The cells from the one with number `index` on, which is at `place`.
    fn cells(
        &self,
        (index, place): (usize, Place),
    ) -> impl Iterator<Item = Glyph> + '_ {
        let before = self.start.cells;
        self.line
            .from(place)
            .take(self.count - index)
            .map(move |g| Glyph { cell: g.cell - before, ..g })
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub at: usize,
    pub end: usize,
    pub line: usize,
    pub first: bool,
    pub(super) ending: RowEnd,
    pub indent: usize,
    pub placement: Option<u8>,
    pub addressable: bool,
    pub folded: usize,
    /// Whether text that is not in the source stands between its cells.
    pub(super) inline: bool,
    pub(super) piece: Option<Piece>,
    /// Cells that are not of a line: a virtual row, a closed fold, or
    /// what stands behind the end of the text. Never more than a window.
    pub(super) own: Vec<Glyph>,
    /// Cells of the piece that an overlay paints over, by their index.
    pub(super) over: Vec<(usize, Glyph)>,
    /// Empty cells an overlay needed behind the end of the text.
    pub(super) padding: Vec<Glyph>,
}

impl Row {
    pub(crate) fn line_end(&self) -> bool {
        self.ending != RowEnd::Wrap
    }

    /// The cells of the row, without what an overlay paints over them.
    pub fn glyphs(&self) -> impl Iterator<Item = Glyph> + '_ {
        self.glyphs_from(|_, _| false).1
    }

    /// The cells from the last remembered place on whose byte and cell are
    /// `before` what is looked for, and the number of the first of them.
    pub(super) fn glyphs_from(
        &self,
        before: impl Fn(usize, usize) -> bool,
    ) -> (usize, impl Iterator<Item = Glyph> + '_) {
        let start = self.piece.as_ref().map(|piece| {
            let first = piece.start.cells;
            let cell = |mark: &Place| mark.cells - first + self.indent;
            let on = piece.marks.partition_point(|m| before(m.byte, cell(m)));
            let mark = on.checked_sub(1).map(|last| piece.marks[last]);
            (on * MARKED, mark.unwrap_or(piece.start))
        });
        let piece = self
            .piece
            .iter()
            .zip(start)
            .flat_map(|(piece, at)| piece.cells(at));
        let indent = self.indent;
        let piece = piece.map(move |g| Glyph { cell: g.cell + indent, ..g });
        let index = start.map_or(0, |(index, _)| index);
        (index, piece.chain(self.own.iter().cloned()))
    }

    fn painted_over<'a>(
        &'a self,
        (first, glyphs): (usize, impl Iterator<Item = Glyph> + 'a),
    ) -> impl Iterator<Item = Glyph> + 'a {
        let on = self.over.partition_point(|&(at, _)| at < first);
        let mut over = self.over[on..].iter().peekable();
        (first..)
            .zip(glyphs)
            .map(move |(index, glyph)| {
                over.next_if(|(at, _)| *at == index)
                    .map_or(glyph, |(_, over)| over.clone())
            })
            .chain(self.padding.iter().cloned())
    }

    /// The cells as they are drawn that start at `cell` or behind it, and
    /// where the one before them ends.
    pub fn painted_from(
        &self,
        cell: usize,
    ) -> (usize, impl Iterator<Item = Glyph> + '_) {
        let glyphs = self.glyphs_from(move |_, start| start < cell);
        let mut glyphs = self.painted_over(glyphs).peekable();
        let mut before = 0;
        while let Some(glyph) = glyphs.next_if(|g| g.cell < cell) {
            before = glyph.cell + glyph.width;
        }
        (before, glyphs)
    }

    /// The cells of the source and the inline text, without the indent.
    pub(super) fn width(&self) -> usize {
        self.piece.as_ref().map_or(0, |piece| piece.width)
    }

    pub(super) fn count(&self) -> usize {
        self.piece.as_ref().map_or(0, |piece| piece.count)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count() == 0 && self.own.is_empty()
    }

    /// The cell behind the last one, or none when nothing is shown.
    pub fn extent(&self) -> usize {
        match self.own.last() {
            Some(last) => last.cell + last.width,
            None if self.count() == 0 => 0,
            None => self.indent + self.width(),
        }
    }

    pub fn cursor_span(&self, at: usize, tab: bool) -> (usize, usize) {
        let start = super::column(self, at, tab);
        let wide = self
            .glyphs_from(|_, cell| cell <= start)
            .1
            .find(|glyph| glyph.cell >= start)
            .map_or(1, |glyph| glyph.width);
        (start, start + wide)
    }

    /// Whether the row starts with the rest of a control character.
    pub(super) fn cut(&self) -> bool {
        let starts = |piece: &Piece| piece.line.cut(piece.start);
        self.piece.as_ref().is_some_and(starts)
    }

    /// Whether inline text stands before `at`.
    pub(super) fn inline_at(&self, at: usize) -> bool {
        self.inline
            && self
                .glyphs_from(|byte, _| byte < at)
                .1
                .any(|g| g.origin == Origin::Inline && g.at == at)
    }
}

/// The same cells at the same places, whatever they are made from.
impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at
            && self.end == other.end
            && self.line == other.line
            && self.first == other.first
            && self.ending == other.ending
            && self.indent == other.indent
            && self.placement == other.placement
            && self.addressable == other.addressable
            && self.folded == other.folded
            && self.over == other.over
            && self.padding == other.padding
            && (self.made_alike(other) || self.glyphs().eq(other.glyphs()))
    }
}

impl Eq for Row {}

impl Row {
    fn made_alike(&self, other: &Self) -> bool {
        let same = match (&self.piece, &other.piece) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.start == b.start && a.count == b.count && a.line == b.line
            }
            _ => false,
        };
        same && self.own == other.own
    }
}
