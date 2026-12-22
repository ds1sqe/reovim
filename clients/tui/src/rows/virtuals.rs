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

pub(super) fn inline(
    source: Vec<Glyph>,
    items: &[&Virtual],
    text: &str,
    tabstop: usize,
) -> Vec<Glyph> {
    if !items.iter().any(|v| v.placement == Virtual::COL) {
        return source;
    }
    let mut out = Vec::new();
    let mut column = 0;
    let mut items = items
        .iter()
        .copied()
        .filter(|item| item.placement == Virtual::COL)
        .peekable();
    for group in source.chunk_by(|a, b| a.at == b.at) {
        insert(&mut out, &mut items, group[0].at, &mut column, tabstop);
        source_group(&mut out, group, text, &mut column, tabstop);
    }
    insert(&mut out, &mut items, usize::MAX, &mut column, tabstop);
    out
}

fn insert<'a>(
    out: &mut Vec<Glyph>,
    items: &mut core::iter::Peekable<impl Iterator<Item = &'a Virtual>>,
    at: usize,
    column: &mut usize,
    tabstop: usize,
) {
    while items.peek().is_some_and(|item| crate::at_of(item.at) <= at) {
        let item = items.next().expect("peeked item");
        out.extend(glyphs(item, Origin::Inline, column, usize::MAX, tabstop));
    }
}

fn source_group(
    out: &mut Vec<Glyph>,
    group: &[Glyph],
    text: &str,
    column: &mut usize,
    tabstop: usize,
) {
    if text.as_bytes().get(group[0].at) != Some(&b'\t') {
        *column += group.iter().map(|g| g.width).sum::<usize>();
        out.extend_from_slice(group);
        return;
    }
    let cells = tabstop - *column % tabstop;
    for i in 0..cells {
        let glyph = group[i.min(group.len() - 1)].clone();
        out.push(glyph);
    }
    *column += cells;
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
        painted: None,
        at,
        end: at,
        line,
        first: false,
        ending: RowEnd::Wrap,
        glyphs: glyphs(item, Origin::Virtual, &mut 0, width, tabstop),
        placement: Some(item.placement),
        addressable: false,
        folded: 0,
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
    let caret = last.glyphs.is_empty() && !last.first;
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
    let source = row.glyphs.len();
    let mut column =
        row.indent + row.glyphs.iter().map(|g| g.width).sum::<usize>();
    for item in items.iter().filter(|v| v.placement == Virtual::EOL) {
        if column >= width {
            break;
        }
        append(&mut row.glyphs, item, Origin::Eol, ' ', 1, column);
        column += 1;
        let left = width - column;
        row.glyphs.extend(glyphs(
            item,
            Origin::Eol,
            &mut column,
            left,
            tabstop,
        ));
    }
    if row.glyphs.len() > source
        && let Some(painted) = &mut row.painted
    {
        painted.truncate(source);
        painted.extend_from_slice(&row.glyphs[source..]);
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
        let Some(rd) = crate::serving(ctx, home, &name) else { continue };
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
        let mut column = 0;
        for row in rows.iter_mut() {
            let cells = row.extent().saturating_sub(row.indent);
            overlay_row(
                row,
                item,
                text,
                (width - row.indent).max(cells),
                column,
            );
            column += cells;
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
    let mut glyphs = row.painted.take().unwrap_or_else(|| row.glyphs.clone());
    for (index, c) in item.text.chars().enumerate() {
        let column = crate::at_of(item.column).saturating_add(index);
        if column < start || column - start >= width || crate::width(c) != 1 {
            continue;
        }
        let column = column - start;
        let Some(index) = blank_index(row, column, text) else { continue };
        blank_padding(&mut glyphs, row, column, width, start);
        let Some(glyph) = glyphs.get_mut(index) else { continue };
        glyph.c = c;
        glyph.meaning = item.style;
    }
    row.painted = Some(glyphs);
}

fn blank_index(row: &Row, column: usize, text: &str) -> Option<usize> {
    let cell = row.indent + column;
    let index = row.glyphs.partition_point(|g| g.cell < cell);
    let Some(glyph) = row.glyphs.get(index) else {
        let end = row.extent().max(row.indent);
        return (row.ending == RowEnd::Last && cell >= end)
            .then(|| row.glyphs.len() + (cell - end));
    };
    if glyph.cell != cell {
        return None;
    }
    (glyph.origin == Origin::Source
        && glyph.c == ' '
        && glyph.width == 1
        && matches!(text.as_bytes().get(glyph.at), Some(b' ' | b'\t')))
    .then_some(index)
}

fn blank_padding(
    glyphs: &mut Vec<Glyph>,
    row: &Row,
    column: usize,
    width: usize,
    start: usize,
) {
    if row.ending != RowEnd::Last {
        return;
    }
    let mut end = glyphs.last().map_or(0, |g| g.cell + g.width - row.indent);
    while end <= column && end < width {
        glyphs.push(Glyph {
            at: row.end,
            tab: None,
            c: ' ',
            width: 1,
            meaning: 0,
            attrs: 0,
            blank: true,
            column: start + end,
            cell: row.indent + end,
            ending: true,
            origin: Origin::Source,
        });
        end += 1;
    }
}
