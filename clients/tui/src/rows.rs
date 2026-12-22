//! One source-to-screen builder for drawing and row motion.

use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{Blank, Values};
use reovim_client_api::looks::Virtual;
use reovim_sdk::look;

pub mod horizontal;
mod virtuals;
pub use virtuals::read;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Source,
    Inline,
    Eol,
    Virtual,
    Fold,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub at: usize,
    /// Cells on either side in this tab, even across a wrap or clip.
    pub tab: Option<(u8, u8)>,
    pub c: char,
    pub width: usize,
    pub meaning: u64,
    pub attrs: u64,
    pub blank: bool,
    pub column: usize,
    pub cell: usize,
    pub ending: bool,
    pub origin: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowEnd {
    Wrap,
    // The text ends here but its line-break marker starts the next row.
    BeforeMarker,
    Last,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub at: usize,
    pub end: usize,
    pub line: usize,
    pub first: bool,
    ending: RowEnd,
    pub indent: usize,
    pub glyphs: Vec<Glyph>,
    pub painted: Option<Vec<Glyph>>,
    pub placement: Option<u8>,
    pub addressable: bool,
    pub folded: usize,
}

impl Row {
    pub(super) fn line_end(&self) -> bool {
        self.ending != RowEnd::Wrap
    }
}

pub fn build(
    text: &str,
    width: usize,
    options: &Values,
    hidden: &[(usize, usize)],
    cursor: usize,
    (from, to): (usize, usize),
    (virtuals, folds): (&[Virtual], &[reovim_client_api::folds::Closed]),
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut at = from;
    let mut hidden_to = 0;
    let mut folds = folds.iter().peekable();
    let first = super::view_options::line_at(text, from);
    let current = super::view_options::line_at(text, cursor);
    for (index, source) in text[from..to].split_terminator('\n').enumerate() {
        let line = first + index;
        let start = at;
        at += source.len() + 1;
        if start < hidden_to {
            continue;
        }
        while folds.peek().is_some_and(|fold| crate::at_of(fold.to) <= start) {
            folds.next();
        }
        if let Some(fold) =
            folds.peek().filter(|v| crate::at_of(v.from) == start)
        {
            rows.push(summary(text, width, fold, options));
            hidden_to = crate::at_of(fold.to);
            continue;
        }
        let at = start;
        let mut glyphs = expanded(source, at, options);
        if current != line {
            retain_visible(&mut glyphs, hidden);
        }
        let end = at + source.len();
        let last = at + source.len() + 1 >= text.len();
        let items = virtuals::line_items(virtuals, at, end, last, text.len());
        glyphs = virtuals::inline(
            glyphs,
            &items,
            text,
            crate::at_of(options.tabstop),
        );
        virtuals::above(
            &mut rows,
            &items,
            at,
            line,
            width,
            crate::at_of(options.tabstop),
        );
        let start = rows.len();
        let indent = continuation_indent(source, at, &glyphs, options);
        line_rows(&mut rows, &glyphs, (at, end, line), width, indent, options);
        virtuals::overlay(&mut rows[start..], &items, text, width);
        virtuals::decorate(
            &mut rows,
            start,
            &items,
            text.len(),
            width,
            crate::at_of(options.tabstop),
        );
    }
    if rows.is_empty() {
        let glyphs = expanded("", from, options);
        let items =
            virtuals::line_items(virtuals, from, from, true, text.len());
        let glyphs = virtuals::inline(
            glyphs,
            &items,
            text,
            crate::at_of(options.tabstop),
        );
        virtuals::above(
            &mut rows,
            &items,
            from,
            first,
            width,
            crate::at_of(options.tabstop),
        );
        let start = rows.len();
        line_rows(&mut rows, &glyphs, (from, from, first), width, 0, options);
        virtuals::overlay(&mut rows[start..], &items, text, width);
        virtuals::decorate(
            &mut rows,
            start,
            &items,
            text.len(),
            width,
            crate::at_of(options.tabstop),
        );
    }
    rows
}

pub fn text_mark(values: &Values) -> &str {
    if values.number || values.relativenumber {
        ""
    } else {
        &values.continuation_mark
    }
}

fn continuation_indent(
    source: &str,
    at: usize,
    glyphs: &[Glyph],
    options: &Values,
) -> usize {
    if !options.wrap {
        return 0;
    }
    let mark = !text_mark(options).is_empty();
    if !options.align_continuations {
        return usize::from(mark);
    }
    let mut rest = source.trim_start_matches([' ', '\t']);
    while let Some(after) = rest.strip_prefix('>').or_else(|| list_body(rest)) {
        rest = after.trim_start_matches([' ', '\t']);
    }
    let start = at + source.len() - rest.len();
    glyphs
        .iter()
        .take_while(|g| g.at < start)
        .map(|g| g.width)
        .sum::<usize>()
        .max(usize::from(mark))
}

fn list_body(text: &str) -> Option<&str> {
    let after = text.strip_prefix(['-', '*', '+']).or_else(|| {
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == text.len() {
            return None;
        }
        rest.strip_prefix(['.', ')'])
    })?;
    after.starts_with([' ', '\t']).then_some(after)
}

fn line_rows(
    rows: &mut Vec<Row>,
    glyphs: &[Glyph],
    (at, end, line): (usize, usize, usize),
    width: usize,
    indent: usize,
    options: &Values,
) {
    let has_source =
        glyphs.iter().any(|g| g.origin == Origin::Source && !g.ending);
    let mut rest = glyphs;
    let mut first = true;
    loop {
        let prefix = if first {
            0
        } else {
            indent
                .min(width.saturating_sub(rest.first().map_or(1, |g| g.width)))
        };
        let take = fit(rest, width - prefix, options);
        let held = &rest[..take];
        let start =
            if first { at } else { held.first().map_or(at, |glyph| glyph.at) };
        let (stop, ending) = match rest.get(take) {
            None => (end, RowEnd::Last),
            Some(g) if g.ending => (g.at, RowEnd::BeforeMarker),
            Some(g) => (g.at, RowEnd::Wrap),
        };
        let last = ending == RowEnd::Last;
        rows.push(Row {
            indent: prefix,
            painted: None,
            at: start,
            end: stop.max(start),
            line,
            first,
            ending,
            glyphs: indexed(held, prefix),
            placement: None,
            folded: 0,
            addressable: held
                .iter()
                .any(|g| g.origin == Origin::Source && !g.ending)
                || last
                    && (!has_source
                        || held.iter().any(|g| g.origin == Origin::Inline)),
        });
        rest = &rest[take..];
        if last {
            break;
        }
        first = false;
    }
    caret_row(rows, width, indent, options);
}

fn indexed(glyphs: &[Glyph], mut cell: usize) -> Vec<Glyph> {
    glyphs
        .iter()
        .cloned()
        .map(|mut glyph| {
            glyph.cell = cell;
            cell += glyph.width;
            glyph
        })
        .collect()
}

fn caret_row(
    rows: &mut Vec<Row>,
    width: usize,
    indent: usize,
    options: &Values,
) {
    let row = rows.last_mut().expect("a source line has a row");
    let Some(last) = row.glyphs.last() else { return };
    if !options.wrap
        || last.origin != Origin::Inline
        || row.glyphs.iter().map(|g| g.width).sum::<usize>()
            < width - row.indent
    {
        return;
    }
    let (at, line) = (last.at, row.line);
    row.ending = RowEnd::Wrap;
    row.addressable =
        row.glyphs.iter().any(|g| g.origin == Origin::Source && !g.ending);
    rows.push(Row {
        indent: indent.min(width.saturating_sub(1)),
        painted: None,
        at,
        end: at,
        line,
        first: false,
        ending: RowEnd::Last,
        glyphs: Vec::new(),
        placement: None,
        addressable: true,
        folded: 0,
    });
}

pub fn top_byte(text: &str, row: &Row) -> usize {
    row.at - usize::from(row.at == text.len() && text.ends_with('\n'))
}

fn fit(glyphs: &[Glyph], width: usize, options: &Values) -> usize {
    if !options.wrap {
        return glyphs.len();
    }
    let mut cells = 0;
    let mut take = 0;
    let mut blank = 0;
    for glyph in glyphs {
        if cells + glyph.width > width && take > 0 {
            break;
        }
        cells += glyph.width;
        take += 1;
        if glyph.blank {
            blank = take;
        }
    }
    if options.break_words && take < glyphs.len() && blank > 0 {
        blank
    } else {
        take
    }
}

pub fn source_width(source: &str, options: &Values) -> usize {
    expanded(source, 0, options).last().map_or(0, |g| g.cell + g.width)
}

fn expanded(source: &str, at: usize, options: &Values) -> Vec<Glyph> {
    let mut glyphs = Vec::new();
    let mut column = 0;
    let tabstop = crate::at_of(options.tabstop);
    let trail = source.trim_end_matches([' ', '\t', '\r']).len();
    for (byte, c) in source.char_indices() {
        let cells = if c == '\t' {
            tabstop - column % tabstop
        } else {
            super::width(c)
        };
        let blank = match c {
            '\t' => Some(&options.listchars.tab),
            ' ' if byte >= trail && options.listchars.trail.mode != 0 => {
                Some(&options.listchars.trail)
            }
            ' ' => Some(&options.listchars.space),
            '\r' if byte + 1 == source.len() => Some(&options.listchars.crlf),
            _ => None,
        };
        if let Some(blank) = blank.filter(|_| options.list) {
            let cells = cells.max(usize::from(c == '\r'));
            blanks(
                &mut glyphs,
                (at + byte, column),
                blank,
                cells,
                c == '\t',
                c == '\r' && byte + 1 == source.len(),
            );
        } else if c == '\t' || c == '\r' {
            blanks(
                &mut glyphs,
                (at + byte, column),
                &Blank { mode: 0, glyph: " ".into(), style: 0 },
                cells,
                true,
                false,
            );
        } else {
            glyphs.push(Glyph {
                at: at + byte,
                tab: None,
                c,
                width: cells,
                meaning: 0,
                attrs: 0,
                blank: c.is_whitespace(),
                column,
                cell: column,
                ending: false,
                origin: Origin::Source,
            });
        }
        column += cells;
    }
    if options.list && !source.ends_with('\r') && options.listchars.lf.mode != 0
    {
        blanks(
            &mut glyphs,
            (at + source.len(), column),
            &options.listchars.lf,
            1,
            false,
            true,
        );
    }
    glyphs
}

fn blanks(
    out: &mut Vec<Glyph>,
    (at, column): (usize, usize),
    blank: &Blank,
    cells: usize,
    tab: bool,
    ending: bool,
) {
    let mut glyphs = blank.glyph.chars();
    let first = glyphs.next().unwrap_or(' ');
    let more = glyphs.next().unwrap_or(first);
    let meaning = if blank.mode == 0 { 0 } else { blank.style };
    let attrs = match blank.mode {
        0 => 0,
        1 => look::DIM,
        _ => look::INVERSE,
    };
    if blank.mode == 1 && !tab {
        out.extend(blank.glyph.chars().map(|c| Glyph {
            at,
            tab: None,
            c,
            width: super::width(c),
            meaning,
            attrs,
            blank: true,
            column,
            cell: column,
            ending,
            origin: Origin::Source,
        }));
        return;
    }
    for i in 0..cells {
        let c = blank_char(blank.mode, i, first, more);
        let edge = |n| u8::try_from(n).unwrap_or(u8::MAX);
        out.push(Glyph {
            at,
            tab: tab.then(|| (edge(i), edge(cells - i - 1))),
            c,
            width: 1,
            meaning,
            attrs,
            blank: true,
            column: column + i,
            cell: column + i,
            ending,
            origin: Origin::Source,
        });
    }
}

pub fn containing(rows: &[Row], at: usize) -> usize {
    rows.iter()
        .rposition(|row| row.placement.is_none() && row.at <= at)
        .unwrap_or(0)
}

pub fn column(row: &Row, at: usize, block: bool) -> usize {
    if row.folded > 0 {
        return 0;
    }
    let mut column = row.indent;
    for glyph in &row.glyphs {
        let stop = match glyph.origin {
            Origin::Source => glyph.at >= at && (!block || glyph.at > at),
            Origin::Inline => glyph.at > at,
            Origin::Eol | Origin::Virtual | Origin::Fold => true,
        };
        if stop {
            break;
        }
        column += glyph.width;
    }
    if block { column.saturating_sub(1) } else { column }
}

const fn landable(row: &Row) -> bool {
    row.addressable
}

pub fn source(rows: &[Row], index: usize, forward: bool) -> usize {
    if forward {
        rows[index..].iter().position(landable).map_or_else(
            || rows[..=index].iter().rposition(landable).unwrap(),
            |i| index + i,
        )
    } else {
        rows[..=index].iter().rposition(landable).unwrap_or_else(|| {
            rows[index..].iter().position(landable).map(|i| index + i).unwrap()
        })
    }
}

#[cfg(test)]
fn advanced(rows: &[Row], at: usize, delta: i64) -> usize {
    advance(rows, at, delta, true).unwrap()
}

pub fn advance(
    rows: &[Row],
    at: usize,
    delta: i64,
    reaches_edge: bool,
) -> Result<usize, reovim_kernel_interface::Error> {
    let motion: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.placement.is_some()
                || landable(row)
                || row.glyphs.iter().any(|g| g.origin == Origin::Inline)
        })
        .map(|(i, _)| i)
        .collect();
    let current = containing(rows, at);
    let on = motion.iter().rposition(|i| *i <= current).unwrap_or(0);
    let amount = isize::try_from(delta).unwrap_or(if delta < 0 {
        isize::MIN
    } else {
        isize::MAX
    });
    let target = on.checked_add_signed(amount).filter(|&i| i < motion.len());
    let target = match target {
        Some(i) => i,
        None if !reaches_edge => {
            return Err(reovim_kernel_interface::Error::NoSpace);
        }
        None if amount < 0 => 0,
        None => motion.len() - 1,
    };
    Ok(source(rows, motion[target], delta >= 0))
}

pub fn position(row: &Row, column: usize) -> usize {
    if row.folded > 0 {
        return row.at;
    }
    let mut cells = row.indent;
    let mut at = None;
    for glyph in &row.glyphs {
        if matches!(glyph.origin, Origin::Eol | Origin::Virtual) {
            break;
        }
        cells += glyph.width;
        if glyph.origin == Origin::Inline {
            continue;
        }
        at = Some(glyph.at);
        if cells > column {
            break;
        }
    }
    at.unwrap_or_else(|| row.glyphs.last().map_or(row.at, |g| g.at))
}

pub fn includes(row: &Row, cursor: usize) -> bool {
    row.placement.is_none()
        && (row.at <= cursor && cursor <= row.end
            || row
                .glyphs
                .iter()
                .any(|g| g.origin == Origin::Inline && g.at == cursor))
}

pub fn hit(row: &Row, column: usize) -> Option<usize> {
    if row.folded > 0 {
        return Some(row.at);
    }
    if row.placement.is_some() {
        return None;
    }
    let mut cells = row.indent;
    for glyph in &row.glyphs {
        cells += glyph.width;
        if cells > column {
            return (glyph.origin != Origin::Eol).then_some(glyph.at);
        }
    }
    row.glyphs
        .last()
        .is_none_or(|g| g.origin != Origin::Eol)
        .then(|| position(row, column))
}

fn block_start(rows: &[Row], mut first: usize) -> usize {
    while first > 0 && rows[first - 1].at == rows[first].at {
        let prior = &rows[first - 1];
        let above = prior.placement == Some(Virtual::ABOVE);
        let inline = prior.glyphs.iter().all(|g| g.origin == Origin::Inline);
        if !above && !inline {
            break;
        }
        first -= 1;
    }
    first
}

pub fn top(
    rows: &[Row],
    cursor: usize,
    top: usize,
    height: usize,
    scrolloff: usize,
) -> usize {
    let margin = scrolloff.min(height / 2);
    let on = containing(rows, cursor);
    let first = block_start(rows, containing(rows, top));
    let target = if first + height > rows.len() && on >= first {
        first
    } else if on < first + margin {
        on.saturating_sub(margin)
    } else if (on + margin).min(rows.len() - 1) >= first + height {
        ((on + margin).min(rows.len() - 1) + 1).saturating_sub(height)
    } else {
        first
    };
    if rows[target].placement == Some(Virtual::BELOW) {
        source(rows, target, true)
    } else {
        target
    }
}

pub fn hidden<'a>(
    runs: impl Iterator<Item = &'a reovim_client_api::display::Run>,
) -> Vec<(usize, usize)> {
    runs.filter(|run| run.style & look::HIDDEN != 0)
        .map(|run| (super::at_of(run.from), super::at_of(run.to)))
        .collect()
}

const fn blank_char(mode: u8, i: usize, first: char, rest: char) -> char {
    if mode != 1 {
        return ' ';
    }
    if i == 0 { first } else { rest }
}

pub fn hidden_spans(
    spans: &[reovim_client_api::window::Span],
    origin: usize,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    spans.iter().filter(|s| s.style == reovim_sdk::sgr::MARKER).map(move |s| {
        (
            crate::at_of(s.from).saturating_sub(origin),
            crate::at_of(s.to).saturating_sub(origin),
        )
    })
}

fn retain_visible(glyphs: &mut Vec<Glyph>, hidden: &[(usize, usize)]) {
    glyphs.retain(|g| {
        !hidden.iter().any(|&(from, to)| from <= g.at && g.at < to)
    });
}

pub fn surrounding(
    text: &str,
    at: usize,
    above: usize,
    below: usize,
) -> (usize, usize) {
    let at = super::boundary(text, at);
    let mut start = text[..at].rfind('\n').map_or(0, |at| at + 1);
    let mut end = start;
    for _ in 0..above {
        if start == 0 {
            break;
        }
        start = text[..start - 1].rfind('\n').map_or(0, |at| at + 1);
    }
    for _ in 0..=below {
        end = text[end..].find('\n').map_or(text.len(), |at| end + at + 1);
        if end == text.len() {
            break;
        }
    }
    (start, end)
}

#[cfg(test)]
mod tests;

fn summary(
    text: &str,
    width: usize,
    fold: &reovim_client_api::folds::Closed,
    options: &Values,
) -> Row {
    let at = crate::at_of(fold.from);
    let header = text[at..].split('\n').next().unwrap_or("");
    let header = header.split("{{{").next().unwrap_or(header).trim_end();
    let text = alloc::format!("+--{} lines: {}", fold.lines, header);
    let mut glyphs = expanded(
        &text,
        at,
        &Values { tabstop: options.tabstop, ..Values::default() },
    );
    let mut cells = 0;
    glyphs.retain_mut(|glyph| {
        let visible = cells <= width;
        cells += glyph.width;
        glyph.at = at;
        glyph.origin = Origin::Fold;
        glyph.meaning = reovim_sdk::sgr::FOLDED;
        visible
    });
    cells = glyphs.iter().map(|g| g.width).sum();
    while cells < width {
        glyphs.push(Glyph {
            at,
            tab: None,
            c: '·',
            width: 1,
            meaning: reovim_sdk::sgr::FOLDED,
            attrs: 0,
            blank: false,
            column: cells,
            cell: cells,
            ending: false,
            origin: Origin::Fold,
        });
        cells += 1;
    }
    Row {
        indent: 0,
        painted: None,
        at,
        end: crate::at_of(fold.to),
        line: crate::at_of(fold.line) + 1,
        first: true,
        ending: RowEnd::Last,
        glyphs,
        placement: None,
        addressable: true,
        folded: crate::at_of(fold.lines),
    }
}
