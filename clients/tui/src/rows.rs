//! One source-to-screen builder for drawing and row motion.

use alloc::vec::Vec;
use reovim_client_api::chrome::view_options::{Blank, Values};
use reovim_sdk::look;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub at: usize,
    pub c: char,
    pub width: usize,
    pub meaning: u64,
    pub attrs: u64,
    pub blank: bool,
    pub column: usize,
    pub ending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub at: usize,
    pub end: usize,
    pub line: usize,
    pub first: bool,
    pub last: bool,
    pub glyphs: Vec<Glyph>,
}

pub fn build(
    text: &str,
    width: usize,
    options: &Values,
    hidden: &[(usize, usize)],
    cursor: usize,
    (from, to): (usize, usize),
) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut at = from;
    let first = super::view_options::line_at(text, from);
    let current = super::view_options::line_at(text, cursor);
    for (index, source) in text[from..to].split_terminator('\n').enumerate() {
        let line = first + index;
        let mut glyphs = expanded(source, at, options);
        if current != line {
            retain_visible(&mut glyphs, hidden);
        }
        line_rows(
            &mut rows,
            &glyphs,
            (at, at + source.len(), line),
            width,
            options,
        );
        at += source.len() + 1;
    }
    if rows.is_empty() {
        let glyphs = expanded("", from, options);
        line_rows(&mut rows, &glyphs, (from, from, first), width, options);
    }
    rows
}

fn line_rows(
    rows: &mut Vec<Row>,
    glyphs: &[Glyph],
    (at, end, line): (usize, usize, usize),
    width: usize,
    options: &Values,
) {
    let mut rest = glyphs;
    let mut first = true;
    loop {
        let take = fit(rest, width, options);
        let held = &rest[..take];
        let start =
            if first { at } else { held.first().map_or(at, |glyph| glyph.at) };
        let last = take == rest.len();
        let stop = if last {
            end
        } else {
            rest.get(take).map_or(end, |glyph| glyph.at)
        };
        rows.push(Row {
            at: start,
            end: stop,
            line,
            first,
            last,
            glyphs: held.to_vec(),
        });
        rest = &rest[take..];
        if last {
            break;
        }
        first = false;
    }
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

fn expanded(source: &str, at: usize, options: &Values) -> Vec<Glyph> {
    let mut glyphs = Vec::new();
    let mut column = 0;
    let trail = source.trim_end_matches([' ', '\t', '\r']).len();
    for (byte, c) in source.char_indices() {
        let cells = if c == '\t' { 8 - column % 8 } else { super::width(c) };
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
                c,
                width: cells,
                meaning: 0,
                attrs: 0,
                blank: c.is_whitespace(),
                column,
                ending: false,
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
            c,
            width: super::width(c),
            meaning,
            attrs,
            blank: true,
            column,
            ending,
        }));
        return;
    }
    for i in 0..cells {
        let c = blank_char(blank.mode, i, first, more);
        out.push(Glyph {
            at,
            c,
            width: 1,
            meaning,
            attrs,
            blank: true,
            column: column + i,
            ending,
        });
    }
}

pub fn containing(rows: &[Row], at: usize) -> usize {
    rows.iter().rposition(|row| row.at <= at).unwrap_or(0)
}

pub fn column(row: &Row, at: usize, block: bool) -> usize {
    let mut column = 0;
    for glyph in &row.glyphs {
        if glyph.at >= at && (!block || glyph.at > at) {
            break;
        }
        column += glyph.width;
    }
    if block { column.saturating_sub(1) } else { column }
}

pub fn advanced(rows: &[Row], at: usize, delta: i64) -> usize {
    let source: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.first || row.glyphs.iter().any(|glyph| !glyph.ending)
        })
        .map(|(index, _)| index)
        .collect();
    let on = source.iter().rposition(|&i| rows[i].at <= at).unwrap_or(0);
    let delta = isize::try_from(delta).unwrap_or(if delta < 0 {
        isize::MIN
    } else {
        isize::MAX
    });
    source[on.saturating_add_signed(delta).min(source.len() - 1)]
}

pub fn position(row: &Row, column: usize) -> usize {
    let mut cells = 0;
    for glyph in &row.glyphs {
        cells += glyph.width;
        if cells > column {
            return glyph.at;
        }
    }
    row.glyphs.last().map_or(row.at, |g| g.at)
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
    let first = containing(rows, top);
    if first + height > rows.len() && on >= first {
        return first;
    }
    if on < first + margin {
        on.saturating_sub(margin)
    } else if (on + margin).min(rows.len() - 1) >= first + height {
        ((on + margin).min(rows.len() - 1) + 1).saturating_sub(height)
    } else {
        first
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
mod tests {
    use super::*;

    #[test]
    fn conceal_and_cursor_line_use_the_same_source_mapping() {
        let values = Values { wrap: true, ..Values::default() };
        let rows = build(
            "**abcd**\nnext\n",
            4,
            &values,
            &[(0, 2), (6, 8)],
            9,
            (0, 14),
        );
        assert_eq!(
            rows[0]
                .glyphs
                .iter()
                .map(|g| g.c)
                .collect::<alloc::string::String>(),
            "abcd"
        );
        assert_eq!(position(&rows[0], 2), 4);
        let rows = build(
            "**abcd**\nnext\n",
            4,
            &values,
            &[(0, 2), (6, 8)],
            0,
            (0, 14),
        );
        assert_eq!(
            rows[0]
                .glyphs
                .iter()
                .map(|g| g.c)
                .collect::<alloc::string::String>(),
            "**ab"
        );
    }

    #[test]
    fn a_wide_scalar_advances_even_at_one_column() {
        let values = Values { wrap: true, ..Values::default() };
        let rows = build("界x\n", 1, &values, &[], 0, (0, "界x\n".len()));
        assert_eq!(position(&rows[0], 0), 0);
        assert_eq!(position(&rows[1], 0), "界".len());
    }
    #[test]
    fn a_large_file_keeps_source_positions_within_the_requested_window() {
        let mut text = "line 0000001\n".repeat(645_000);
        text.push_str("tail\n");
        let values = Values::default();
        let range = super::surrounding(&text, 0, 0, 2);
        let rows = build(&text, 80, &values, &[], 0, range);
        assert_eq!(rows[0].line, 1);
        assert_eq!(rows[2].line, 3);
        assert!(rows.iter().all(|row| row.at >= range.0 && row.end < range.1));
        let range = super::surrounding(&text, text.len() - 2, 1, 0);
        let rows = build(&text, 80, &values, &[], text.len() - 2, range);
        assert_eq!(rows[0].line, 645_000);
        assert_eq!(rows[1].line, 645_001);
        assert_eq!(position(&rows[1], 0), text.len() - 5);
    }
    #[test]
    fn end_markers_do_not_create_an_extra_motion_row() {
        let text = alloc::format!("{}\nnext\n", "a".repeat(80));
        let values = Values { wrap: true, list: true, ..Values::default() };
        let rows = build(&text, 80, &values, &[], 0, (0, text.len()));
        assert_eq!(rows[1].glyphs[0].c, '$');
        let next = super::advanced(&rows, 0, 1);
        assert_eq!(position(&rows[next], 0), 81);
        assert_eq!(rows[next].line, 2);
        assert_eq!(position(&rows[super::advanced(&rows, 81, -1)], 0), 0);
    }

    #[test]
    fn a_boundary_anchor_belongs_to_the_following_source_row_once() {
        use reovim_client_api::looks::Virtual;
        let text = alloc::format!("{}\nnext\n", "a".repeat(160));
        let values = Values { wrap: true, ..Values::default() };
        let rows = build(&text, 80, &values, &[], 80, (0, text.len()));
        let virtuals =
            [Virtual { at: 80, priority: 0, text: "answer".into(), style: 0 }];
        let empty: &[Virtual] = &[];
        assert_eq!(crate::anchored(&virtuals, &rows[0]), empty);
        assert_eq!(crate::anchored(&virtuals, &rows[1]), virtuals);
        let above = [Virtual { at: 0, ..virtuals[0].clone() }];
        let first = crate::visible_top(&rows[..2], &above, 80, 2);
        assert_eq!(rows[first].at, 80);
    }
}
