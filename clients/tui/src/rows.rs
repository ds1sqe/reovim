//! One source-to-screen builder for drawing and row motion.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::Values;
use reovim_client_api::looks::Virtual;
use reovim_sdk::look;

mod cells;
pub mod horizontal;
mod row;
mod virtuals;
mod wrap;
use cells::Line;
pub use row::Row;
use row::RowEnd;
pub use virtuals::read;
pub use wrap::Near;
use wrap::{Kept, Source};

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

/// The rows of the source `from..to`. Of a line that has more of them
/// than are `near` a place that matters, the others are left out.
pub fn build(
    text: &Rc<String>,
    width: usize,
    options: &Values,
    hidden: &[(usize, usize)],
    near: Near,
    (from, to): (usize, usize),
    (virtuals, folds): (&[Virtual], &[reovim_client_api::folds::Closed]),
) -> Vec<Row> {
    let mut at = from;
    let mut hidden_to = 0;
    let mut folds = folds.iter().peekable();
    let first = super::view_options::line_at(text, from);
    let current = super::view_options::line_at(text, near.cursor);
    let shared = Rc::new(options.clone());
    let tabstop = crate::at_of(options.tabstop);
    let mut kept = Kept::new(near);
    let source_line = |kept: &mut Kept, at, end, number, last| {
        let items = virtuals::line_items(virtuals, at, end, last, text.len());
        let mut line = Line::new(text, (at, end), &shared);
        if current != number {
            line.conceal(hidden);
        }
        line.insert(&items);
        let line = Rc::new(line);
        virtuals::above(&mut kept.rows, &items, at, number, width, tabstop);
        let start = kept.rows.len();
        let indent = if from == to {
            0
        } else {
            continuation_indent(&text[at..end], at, &line, options)
        };
        let source = Source { line, at, end, number, width, indent, options };
        kept.line(&source);
        let rows = &mut kept.rows;
        virtuals::overlay(&mut rows[start..], &items, text, width);
        virtuals::decorate(rows, start, &items, text.len(), width, tabstop);
    };
    for (index, source) in text[from..to].split_terminator('\n').enumerate() {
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
            kept.whole(summary(text, width, fold, options));
            hidden_to = crate::at_of(fold.to);
            continue;
        }
        let end = start + source.len();
        source_line(&mut kept, start, end, first + index, at >= text.len());
    }
    if kept.rows.is_empty() {
        source_line(&mut kept, from, from, first, true);
    }
    kept.rows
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
    line: &Line,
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
    line.from(line.start())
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

pub fn top_byte(text: &str, row: &Row) -> usize {
    row.at - usize::from(row.at == text.len() && text.ends_with('\n'))
}

/// The cells of a whole line that is not on the screen.
pub fn source_width(source: &str, options: &Values) -> usize {
    let line = whole(source, options);
    line.from(line.start()).last().map_or(0, |g| g.column + g.width)
}

fn whole(source: &str, options: &Values) -> Line {
    let text = Rc::new(String::from(source));
    Line::new(&text, (0, source.len()), &Rc::new(options.clone()))
}

pub fn containing(rows: &[Row], at: usize) -> usize {
    rows.iter()
        .rposition(|row| row.placement.is_none() && row.at <= at)
        .unwrap_or(0)
}

/// The row that the cursor on `at` is drawn in: of a control character that
/// is cut in two the first, as in Neovim, where [`containing`] is the last.
pub fn drawn(rows: &[Row], at: usize) -> usize {
    let mut on = containing(rows, at);
    while rows[on].at == at && rows[on].cut() {
        let source = |row: &Row| row.placement.is_none();
        let Some(before) = rows[..on].iter().rposition(source) else { break };
        on = before;
    }
    on
}

pub fn column(row: &Row, at: usize, block: bool) -> usize {
    if row.folded > 0 {
        return 0;
    }
    // The end of the row, when no cell is behind the place started from.
    let mut column = row.indent + row.width();
    for glyph in row.glyphs_from(|byte, _| byte < at).1 {
        column = glyph.cell;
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
    advance(rows, containing(rows, at), delta, true).unwrap()
}

/// The row `delta` rows from the one with number `current`.
pub fn advance(
    rows: &[Row],
    current: usize,
    delta: i64,
    reaches_edge: bool,
) -> Result<usize, reovim_kernel_interface::Error> {
    let motion: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.placement.is_some() || landable(row) || row.inline
        })
        .map(|(i, _)| i)
        .collect();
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
    source_before(row.glyphs_from(|_, cell| cell <= column).1, column)
        .or_else(|| source_before(row.glyphs(), column))
        .unwrap_or_else(|| row.glyphs().last().map_or(row.at, |g| g.at))
}

/// The last place where the cursor is no lower than row `index`. A tab that
/// goes on in the next row has it there.
pub fn last_place(rows: &[Row], index: usize) -> usize {
    let last = |row: &Row| {
        if row.line_end() {
            return Some(row.end);
        }
        let at = position(row, usize::MAX);
        if drawn(rows, at) <= index {
            return Some(at);
        }
        let before = |g: &Glyph| g.origin == Origin::Source && g.at < at;
        row.glyphs().filter(before).last().map(|glyph| glyph.at)
    };
    let mut above = rows[..=index].iter().rev().filter(|row| landable(row));
    above.find_map(last).unwrap_or(rows[0].at)
}

/// The first place where the cursor is no higher than row `index`: a cut
/// control character has it above its rest.
pub fn first_place(rows: &[Row], index: usize) -> usize {
    let index = source(rows, index, true);
    let at = rows[index].at;
    if drawn(rows, at) >= index {
        return at;
    }
    let behind = |row: &Row| {
        if row.at > at {
            return Some(row.at);
        }
        let mut glyphs = row.glyphs();
        glyphs.find(|g| g.origin == Origin::Source && g.at > at).map(|g| g.at)
    };
    let mut rest = rows[index..].iter().filter(|row| landable(row));
    rest.find_map(behind).unwrap_or(at)
}

/// The last place of the source among cells up to the one at `column`.
fn source_before(
    glyphs: impl Iterator<Item = Glyph>,
    column: usize,
) -> Option<usize> {
    let mut at = None;
    for glyph in glyphs {
        if matches!(glyph.origin, Origin::Eol | Origin::Virtual) {
            break;
        }
        if glyph.origin == Origin::Inline {
            continue;
        }
        at = Some(glyph.at);
        if glyph.cell + glyph.width > column {
            break;
        }
    }
    at
}

pub fn includes(row: &Row, cursor: usize) -> bool {
    row.placement.is_none()
        && (row.at <= cursor && cursor <= row.end || row.inline_at(cursor))
}

pub fn hit(row: &Row, column: usize) -> Option<usize> {
    if row.folded > 0 {
        return Some(row.at);
    }
    if row.placement.is_some() {
        return None;
    }
    let mut glyphs = row.glyphs_from(|_, cell| cell <= column).1;
    if let Some(glyph) = glyphs.find(|g| g.cell + g.width > column) {
        return (glyph.origin != Origin::Eol).then_some(glyph.at);
    }
    row.own
        .last()
        .is_none_or(|g| g.origin != Origin::Eol)
        .then(|| position(row, column))
}

fn block_start(rows: &[Row], mut first: usize) -> usize {
    while first > 0 && rows[first - 1].at == rows[first].at {
        let prior = &rows[first - 1];
        let above = prior.placement == Some(Virtual::ABOVE);
        let inline = prior.glyphs().all(|g| g.origin == Origin::Inline);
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
    let on = drawn(rows, cursor);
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
    let options = Values { tabstop: options.tabstop, ..Values::default() };
    let line = whole(&text, &options);
    let folded = |glyph| Glyph {
        at,
        origin: Origin::Fold,
        meaning: reovim_sdk::sgr::FOLDED,
        ..glyph
    };
    // One cell more than fits tells that the row goes on.
    let mut own: Vec<_> = line
        .from(line.start())
        .take_while(|glyph| glyph.cell <= width)
        .map(folded)
        .collect();
    let shown = own.last().map_or(0, |glyph| glyph.cell + glyph.width);
    own.extend((shown..width).map(|cell| {
        folded(Glyph {
            at,
            tab: None,
            c: '·',
            width: 1,
            meaning: 0,
            attrs: 0,
            blank: false,
            column: cell,
            cell,
            ending: false,
            origin: Origin::Fold,
        })
    }));
    Row {
        indent: 0,
        at,
        end: crate::at_of(fold.to),
        line: crate::at_of(fold.line) + 1,
        first: true,
        ending: RowEnd::Last,
        placement: None,
        addressable: true,
        folded: crate::at_of(fold.lines),
        inline: false,
        piece: None,
        own,
        over: Vec::new(),
        padding: Vec::new(),
    }
}
