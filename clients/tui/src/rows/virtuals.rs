//! Virtual cells and rows join source geometry before any consumer maps it.

use alloc::vec::Vec;
use reovim_client_api::looks::{self, Virtual};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::ops;

use super::{Glyph, Origin, Row, RowEnd};

pub(super) fn line_items(
    items: &[Virtual],
    at: usize,
    end: usize,
    last: bool,
    eof: usize,
) -> Vec<&Virtual> {
    items
        .iter()
        .filter(|v| {
            let anchor = crate::at_of(v.at);
            v.placement <= Virtual::OVERLAY
                && anchor >= at
                && (anchor <= end || last && anchor == eof)
        })
        .collect()
}

fn glyphs(
    item: &Virtual,
    origin: Origin,
    column: &mut usize,
    width: usize,
    tabstop: usize,
) -> Vec<Glyph> {
    let mut out = Vec::new();
    let start = *column;
    for c in item.text.chars() {
        let cells = if c == '\t' {
            tabstop - *column % tabstop
        } else {
            crate::width(c)
        };
        let cut = *column - start + cells > width;
        if cut && origin != Origin::Virtual {
            break;
        }
        append(&mut out, item, origin, c, cells, *column);
        *column += cells;
        // Keep the first cut glyph so a whole row has a measurable edge.
        if cut {
            break;
        }
    }
    out
}

fn append(
    out: &mut Vec<Glyph>,
    item: &Virtual,
    origin: Origin,
    c: char,
    width: usize,
    column: usize,
) {
    let glyph = Glyph {
        at: crate::at_of(item.at),
        tab: None,
        c: if c == '\t' { ' ' } else { c },
        width: if c == '\t' { 1 } else { width },
        meaning: item.style,
        attrs: 0,
        blank: c.is_whitespace(),
        column,
        cell: column,
        ending: false,
        origin,
    };
    if c == '\t' {
        out.extend((0..width).map(|i| Glyph { cell: column + i, ..glyph }));
    } else {
        out.push(glyph);
    }
}

fn whole(
    item: &Virtual,
    at: usize,
    line: usize,
    width: usize,
    tabstop: usize,
) -> Row {
    Row {
        indent: 0,
        at,
        end: at,
        line,
        first: false,
        ending: RowEnd::Wrap,
        placement: Some(item.placement),
        addressable: false,
        folded: 0,
        inline: false,
        piece: None,
        own: glyphs(item, Origin::Virtual, &mut 0, width, tabstop),
        over: Vec::new(),
        padding: Vec::new(),
    }
}

pub(super) fn above(
    out: &mut Vec<Row>,
    items: &[&Virtual],
    at: usize,
    line: usize,
    width: usize,
    tabstop: usize,
) {
    out.extend(
        items
            .iter()
            .filter(|v| v.placement == Virtual::ABOVE)
            .map(|v| whole(v, at, line, width, tabstop)),
    );
}

pub(super) fn decorate(
    out: &mut Vec<Row>,
    first: usize,
    items: &[&Virtual],
    eof: usize,
    width: usize,
    tabstop: usize,
) {
    if items.iter().all(|v| v.placement == Virtual::COL) {
        return;
    }
    let mut source = out.split_off(first);
    let last = source.last().expect("a source line has a row");
    let caret = last.is_empty() && !last.first;
    let index = source.len().saturating_sub(1 + usize::from(caret));
    eol(&mut source[index], items, width, tabstop);
    for row in source {
        let (at, end, last, line) =
            (row.at, row.end, row.ending == RowEnd::Last, row.line);
        out.push(row);
        out.extend(
            items
                .iter()
                .filter(|v| below(v, at, end, last, eof))
                .map(|v| whole(v, at, line, width, tabstop)),
        );
    }
}

fn below(
    item: &Virtual,
    at: usize,
    end: usize,
    last: bool,
    eof: usize,
) -> bool {
    let anchor = crate::at_of(item.at);
    item.placement == Virtual::BELOW
        && anchor >= at
        && (anchor < end || last && (anchor == end || anchor == eof))
}

fn eol(row: &mut Row, items: &[&Virtual], width: usize, tabstop: usize) {
    let mut column = row.indent + row.width();
    for item in items.iter().filter(|v| v.placement == Virtual::EOL) {
        if column >= width {
            break;
        }
        append(&mut row.own, item, Origin::Eol, ' ', 1, column);
        column += 1;
        let left = width - column;
        row.own.extend(glyphs(item, Origin::Eol, &mut column, left, tabstop));
    }
    if !row.own.is_empty() {
        row.padding.clear();
    }
}

pub fn read(
    ctx: &dyn Calls,
    draft: Rd,
    text: &str,
    range: (usize, usize),
    window: Rd,
) -> Result<Vec<Virtual>, Error> {
    let Some(name) = ops::info(ctx, draft)?.name else { return Ok(Vec::new()) };
    let range = looks::Range {
        window,
        from: crate::as64(range.0),
        to: crate::as64(range.1),
    };
    let mut result = Vec::new();
    for home in ops::children(ctx, reovim_client::SELF)? {
        let Ok(Some(rd)) = crate::serving(ctx, home, &name) else {
            continue;
        };
        let Ok(h) = ctx.open(rd, Rights::READ) else { continue };
        let answer = looks::Call(&mut &*ctx, h).lines(range.clone());
        ops::close(ctx, h)?;
        collect(ctx, rd, text, &range, answer, &mut result);
    }
    if result.iter().any(|v| v.until != 0) {
        let now = crate::retained::now(ctx)?;
        result.retain(|v| crate::retained::alive(v.until, now));
    }
    result.sort_by_key(|line| (line.at, line.placement, line.priority));
    Ok(result)
}

fn collect(
    ctx: &dyn Calls,
    rd: Rd,
    text: &str,
    range: &looks::Range,
    answer: Result<Vec<Virtual>, Error>,
    out: &mut Vec<Virtual>,
) {
    match answer {
        Ok(items) => {
            let invalid =
                items.iter().any(|v| !crate::valid_virtual(text, range, v));
            out.extend(
                items
                    .into_iter()
                    .filter(|v| crate::valid_virtual(text, range, v)),
            );
            if invalid {
                crate::grumbled(ctx, rd, Error::Invalid);
            }
        }
        Err(Error::Unsupported) => (),
        Err(error) => crate::grumbled(ctx, rd, error),
    }
}

pub(super) fn overlay(
    rows: &mut [Row],
    items: &[&Virtual],
    text: &str,
    width: usize,
) {
    for item in items.iter().filter(|v| v.placement == Virtual::OVERLAY) {
        for row in rows.iter_mut() {
            let start = row.piece.as_ref().map_or(0, |p| p.start.cells);
            let width = (width - row.indent).max(row.width());
            overlay_row(row, item, text, width, start);
        }
    }
}

fn overlay_row(
    row: &mut Row,
    item: &Virtual,
    text: &str,
    width: usize,
    start: usize,
) {
    let first = crate::at_of(item.column);
    for (index, c) in item.text.chars().enumerate() {
        let column = first.saturating_add(index);
        if column < start || column - start >= width || crate::width(c) != 1 {
            continue;
        }
        paint_over(row, column - start, start, (c, item.style), text);
    }
}

fn paint_over(
    row: &mut Row,
    column: usize,
    start: usize,
    (c, meaning): (char, u64),
    text: &str,
) {
    if column >= row.width() {
        pad_to(row, column, start);
        let index = column - row.width();
        if let Some(glyph) = row.padding.get_mut(index) {
            (glyph.c, glyph.meaning) = (c, meaning);
        }
        return;
    }
    let Some((index, glyph)) = blank_at(row, column, text) else { return };
    let glyph = Glyph { c, meaning, ..glyph };
    match row.over.binary_search_by_key(&index, |over| over.0) {
        Ok(at) => row.over[at].1 = glyph,
        Err(at) => row.over.insert(at, (index, glyph)),
    }
}

/// The blank of the source at `column`, which an overlay may paint over.
fn blank_at(row: &Row, column: usize, text: &str) -> Option<(usize, Glyph)> {
    let cell = row.indent + column;
    let (first, glyphs) = row.glyphs_from(|_, start| start <= cell);
    let (index, glyph) =
        (first..).zip(glyphs).find(|(_, glyph)| glyph.cell >= cell)?;
    (glyph.cell == cell
        && glyph.origin == Origin::Source
        && glyph.c == ' '
        && glyph.width == 1
        && matches!(text.as_bytes().get(glyph.at), Some(b' ' | b'\t')))
    .then_some((index, glyph))
}

/// Empty cells from the end of the text to `column`.
fn pad_to(row: &mut Row, column: usize, start: usize) {
    if row.ending != RowEnd::Last {
        return;
    }
    let from = row.width() + row.padding.len();
    row.padding.extend((from..=column).map(|cell| Glyph {
        at: row.end,
        tab: None,
        c: ' ',
        width: 1,
        meaning: 0,
        attrs: 0,
        blank: true,
        column: start + cell,
        cell: row.indent + cell,
        ending: true,
        origin: Origin::Source,
    }));
}
