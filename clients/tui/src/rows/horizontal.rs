//! A nowrap window starts at a display cell in the complete source row.

use super::{Origin, Row};

impl Row {
    pub fn extent(&self) -> usize {
        self.glyphs.last().map_or(0, |g| g.cell + g.width)
    }

    pub fn cursor_span(&self, at: usize, tab: bool) -> (usize, usize) {
        let start = super::column(self, at, tab);
        let glyph = self.glyphs.partition_point(|g| g.cell < start);
        let wide = self.glyphs.get(glyph).map_or(1, |g| g.width);
        (start, start + wide)
    }
}

pub fn follow(
    row: &Row,
    span: (usize, usize),
    left: usize,
    width: usize,
    margin: usize,
) -> usize {
    let (start, end) = span;
    let extent = row.extent().max(end);
    let inset = inset(width, span, margin);
    let lowest = (end + inset.min(extent - end)).saturating_sub(width);
    let highest = start.saturating_sub(inset);
    left.clamp(lowest.min(highest), highest)
}

fn inset(width: usize, (start, end): (usize, usize), margin: usize) -> usize {
    let spare = width.saturating_sub(end - start);
    margin.min(spare.saturating_sub(2) / 2) + usize::from(spare >= 2)
}

#[derive(Clone, Copy, Default)]
pub struct Clip {
    pub left: usize,
    pub first: bool,
    pub last: bool,
}

impl Clip {
    pub fn new(
        row: &Row,
        left: usize,
        width: usize,
        cursor: Option<(usize, usize)>,
    ) -> Self {
        if row.placement.is_some() || row.folded != 0 {
            return Self { last: row.extent() > width, ..Self::default() };
        }
        let extent = row.extent();
        let edge = left + width - 1;
        Self {
            left,
            first: left > 0
                && extent > 0
                && cursor.is_none_or(|(s, _)| s > left),
            last: (width > 1 || left == 0)
                && extent > edge + 1
                && cursor.is_none_or(|(_, e)| e <= edge),
        }
    }

    pub fn text_start(self) -> usize {
        self.left + usize::from(self.first)
    }

    pub fn hit(self, row: &Row, col: usize, width: usize) -> Option<usize> {
        let last = width.saturating_sub(1 + usize::from(self.last));
        let col = col.min(last).max(usize::from(self.first));
        super::hit(row, self.left + col)
    }
}

fn nearest(row: &Row, start: usize, stop: usize) -> usize {
    let i = row.glyphs.partition_point(|g| g.cell < start);
    let glyphs = row.glyphs[i..].iter().take_while(|g| g.cell < stop);
    glyphs
        .filter(|g| g.origin == Origin::Source && !g.ending)
        .find(|g| g.cell + g.width <= stop)
        .map_or_else(|| super::position(row, start), |g| g.at)
}

pub fn pan(
    row: &Row,
    at: usize,
    tab: bool,
    width: usize,
    left: usize,
    margin: usize,
    request: &reovim_client_api::windows::pointer_rows::Pan,
) -> (usize, usize) {
    let span = row.cursor_span(at, tab);
    let extent = row.extent().max(span.1);
    let inset = inset(width, span, margin);
    let left = match request.align {
        1 => span.0.saturating_sub(inset),
        2 => (span.1 + inset).saturating_sub(width),
        _ if request.delta < 0 => {
            left.saturating_sub(crate::at_of(request.delta.unsigned_abs()))
        }
        _ => left.saturating_add(crate::at_of(request.delta.unsigned_abs())),
    }
    .min(extent.saturating_sub(1 + inset));
    let start = if left == 0 { 0 } else { left + inset };
    let end = left + width - if left + width >= extent { 0 } else { inset };
    let cursor = if span.0 < start {
        nearest(row, start, end)
    } else if span.1 > end {
        let i = row.glyphs.partition_point(|g| g.cell + g.width <= end);
        row.glyphs[..i]
            .iter()
            .rev()
            .find(|g| g.origin == Origin::Source && !g.ending)
            .map_or(at, |g| g.at)
    } else {
        at
    };
    (left, cursor)
}
