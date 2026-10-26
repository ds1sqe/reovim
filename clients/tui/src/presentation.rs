//! Draw source rows using the same geometry as rows.advance.

use crate::{
    Frame, Timed, Tui, as64, at_of, boundary, cell, rows, view_options,
};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{BAR, display};
use reovim_sdk::{look, sgr};

impl Tui {
    pub(super) fn laid_out(&self, cols: u16, height: u16) -> Frame {
        self.syntax_pending.set(false);
        let Some(view) = self.shown.as_ref() else {
            return Frame {
                status: self.status_row(cols, 0, ""),
                ..Frame::default()
            };
        };
        let width = usize::from(cols.max(1));
        let lines = self.laid.as_ref().map_or(1, |laid| laid.line_count);

        let height = usize::from(height.saturating_sub(1).max(1));
        let text = self.text();
        let cursor = boundary(text, self.local_at(view.cursor));
        let requested_top =
            self.layout.initial(view).saturating_sub(self.origin());
        let margin = at_of(self.options.values.scrolloff).min(height / 2);
        let look_height =
            if self.options.values.wrap { height * 2 } else { height };
        let look_range =
            source_range(text, requested_top, cursor, look_height, margin);
        let range =
            source_range(text, requested_top, cursor, height * 2, margin);
        let look_end = look_range.1
            - usize::from(
                look_range.1 > look_range.0
                    && text.as_bytes()[look_range.1 - 1] == b'\n',
            );
        let signs = self.signs(&reovim_client_api::looks::Range {
            from: as64(look_range.0 + self.origin()),
            to: as64(look_range.1 + self.origin()),
        });
        let sign_column = crate::signs::shown(
            &self.options.values.signcolumn,
            !signs.is_empty(),
        ) && width > 1;
        self.layout.signs.set(sign_column);
        let gutter = self.options.width(lines, width, sign_column);
        let width = width - gutter;
        let mut decorations = decorated(self, &[(look_range.0, look_end)]);
        let rows = rows::build(
            text,
            width,
            &self.options.values,
            &rows::hidden(decorations.iter().map(|(_, run)| run)),
            cursor,
            range,
        );
        let first = rows::top(
            &rows,
            cursor,
            requested_top,
            height,
            at_of(self.options.values.scrolloff),
        );
        let bytes: Vec<_> = rows[first..]
            .iter()
            .take(height)
            .map(|row| (row.at, row.end))
            .collect();
        let mut virtuals = self.lines(&bytes);
        let shown = &rows[first..rows.len().min(first + height)];
        let shift = crate::visible_top(shown, &virtuals, cursor, height);
        let first = first + shift;
        self.layout.top.set(rows[first].at + self.origin());
        let bytes: Vec<_> = rows[first..]
            .iter()
            .take(height)
            .map(|row| (row.at, row.end))
            .collect();
        if shift > 0 {
            virtuals = self.lines(&bytes);
        }
        if shift > 0 && !self.options.values.wrap {
            decorations = decorated(self, &bytes);
        }
        let mut layers = decorations;
        layers.extend(self.timed(Timed::Tokens, || self.tokens(&bytes)));
        layers.sort_by_key(|(priority, _)| *priority);
        let mut served: Vec<_> =
            layers.into_iter().map(|(_, run)| run).collect();
        served.extend(view.spans.iter().map(|span| display::Run {
            from: span.from.saturating_sub(self.origin() as u64),
            to: span.to.saturating_sub(self.origin() as u64),
            style: self.theme.values.look(span.style),
        }));
        let mut frame = Frame {
            status: self.status_row(cols, cursor, &view.status),
            shape: view.shape,
            ..Frame::default()
        };
        draw_rows(
            self,
            &mut frame,
            &rows,
            first,
            (width, height, gutter),
            (&served, &virtuals, &signs),
        );
        frame
    }
}

fn paint_row(
    tui: &Tui,
    frame: &mut Frame,
    row: &rows::Row,
    width: usize,
    served: &[display::Run],
    current: usize,
) {
    let values = &tui.options.values;
    let theme = &tui.theme.values;
    let cursorline = values.cursorline && row.line == current;
    let normal = crate::theme::normal(theme);
    let background = look::over(
        normal,
        if cursorline { theme.look(sgr::CURSORLINE) } else { 0 },
    );
    let mut text = String::new();
    let mut styles = Vec::new();
    let mut column = 0;
    for glyph in &row.glyphs {
        if column + glyph.width > width {
            break;
        }
        let style =
            resolved(glyph.at, theme.look(glyph.meaning) | glyph.attrs, served);
        if row.line != current && style & look::HIDDEN != 0 {
            continue;
        }
        let base = if values.colorcolumn.contains(&as64(glyph.column + 1)) {
            look::over(background, theme.look(sgr::COLORCOLUMN))
        } else {
            background
        };
        text.push(glyph.c);
        styles.extend(core::iter::repeat_n(
            look::over(base, style & !look::HIDDEN),
            glyph.width,
        ));
        column += glyph.width;
    }
    if cursorline
        || !values.colorcolumn.is_empty()
        || crate::theme::colored_background(normal)
    {
        let start = row.glyphs.first().map_or(0, |glyph| glyph.column);
        pad(
            &mut text,
            &mut styles,
            (width, start),
            background,
            &values.colorcolumn,
            theme,
        );
    }
    let ending = if styles.len() < width {
        resolved(row.end, background, served)
    } else {
        0
    };
    styles.push(ending);
    frame.runs.push(crate::coalesced(&text, &styles));
    frame.lines.push(text);
}
fn resolved(at: usize, mut style: u64, runs: &[display::Run]) -> u64 {
    for run in runs {
        if run.from <= as64(at) && as64(at) < run.to && run.style != 0 {
            style = look::over(style, run.style);
        }
    }
    style
}

fn pad(
    text: &mut String,
    styles: &mut Vec<u64>,
    (width, start): (usize, usize),
    background: u64,
    columns: &[u64],
    theme: &sgr::Theme,
) {
    while styles.len() < width {
        let style = if columns.contains(&as64(start + styles.len() + 1)) {
            look::over(background, theme.look(sgr::COLORCOLUMN))
        } else {
            background
        };
        text.push(' ');
        styles.push(style);
    }
}

fn draw_rows(
    tui: &Tui,
    frame: &mut Frame,
    rows: &[rows::Row],
    first: usize,
    (width, height, gutter): (usize, usize, usize),
    (served, virtuals, signs): (
        &[display::Run],
        &[reovim_client_api::looks::Virtual],
        &[reovim_client_api::looks::Sign],
    ),
) {
    let view = tui.shown.as_ref().expect("draw follows a View");
    let cursor = boundary(tui.text(), tui.local_at(view.cursor));
    let current = view_options::line_at(tui.text(), cursor);
    for (index, row) in rows[first..].iter().enumerate().take(height) {
        if frame.lines.len() >= height {
            break;
        }
        let on = frame.lines.len();
        paint_row(tui, frame, row, width, served, current);
        if rows::containing(rows, cursor) == first + index {
            let tab =
                view.shape != BAR && tui.text()[cursor..].starts_with('\t');
            frame.cursor =
                (cell(on), cell(rows::column(row, cursor, tab).min(width - 1)));
        }
        let sign_width = usize::from(tui.layout.signs.get());
        number(tui, frame, row, on, current, gutter - sign_width);
        if sign_width > 0 {
            let line = (row.line + tui.first_line()).saturating_sub(1) as u64;
            let sign = signs.iter().find(|sign| row.first && sign.line == line);
            crate::signs::paint(frame, on, sign, &tui.theme.values);
        }
        let before = frame.lines.len();
        crate::virtual_rows(
            frame,
            crate::anchored(virtuals, row),
            width,
            height,
            &tui.theme.values,
        );
        view_options::empty_gutters(frame, before, gutter, &tui.theme.values);
    }
}

fn number(
    tui: &Tui,
    frame: &mut Frame,
    row: &rows::Row,
    on: usize,
    current: usize,
    gutter: usize,
) {
    if row.first {
        view_options::numbered(
            frame,
            on,
            (row.line + tui.first_line(), current + tui.first_line(), gutter),
            &tui.options,
            &tui.theme.values,
        );
        return;
    }
    view_options::empty_gutters(frame, on, gutter, &tui.theme.values);
}

fn source_range(
    text: &str,
    top: usize,
    cursor: usize,
    height: usize,
    margin: usize,
) -> (usize, usize) {
    let range = rows::surrounding(text, top, margin, height + margin - 1);
    if (range.0..range.1).contains(&cursor)
        || range.1 == text.len() && cursor == text.len()
    {
        return range;
    }
    rows::surrounding(text, cursor, height + margin - 1, height + margin - 1)
}

fn decorated(tui: &Tui, bytes: &[(usize, usize)]) -> Vec<(u64, display::Run)> {
    tui.looks(bytes)
        .into_iter()
        .map(|span| {
            (
                span.priority,
                display::Run {
                    from: span.from,
                    to: span.to,
                    style: tui.theme.values.look(span.style),
                },
            )
        })
        .collect()
}
