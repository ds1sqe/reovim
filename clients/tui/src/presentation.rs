//! Draw source rows using the same geometry as rows.advance.

use crate::{
    Frame, Timed, Tui, as64, at_of, boundary, cell, rows, view_options,
};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::{BAR, display};
use reovim_kernel_interface::Error;
use reovim_sdk::{look, sgr};

impl Tui {
    pub(super) fn laid_out(
        &self,
        cols: u16,
        height: u16,
        focused: bool,
    ) -> Result<Frame, Error> {
        let Some(view) = self.pane.shown.as_ref() else {
            return self.empty_frame(cols);
        };
        let width = view_options::content_columns(
            usize::from(cols.max(1)),
            self.pane.options.scrollbar && self.pane.layout.editing.get(),
        );

        let height = usize::from(height.saturating_sub(1).max(1));
        let text = self.text();
        let cursor = boundary(text, self.local_at(view.cursor));
        let requested_top =
            self.pane.layout.initial(view).saturating_sub(self.origin());
        let folds = self.fold_snapshot()?;
        let (range, look_range) =
            self.source_ranges(requested_top, cursor, height, &folds.items);
        let facts_gutter = self.gutter(width, self.pane.layout.signs.get());
        let (snapshot, prepared) = self.source_geometry(
            cols,
            (width, height),
            range,
            look_range,
            folds,
        )?;
        let signs = crate::signs::selected(snapshot.signs);
        if !self.expiring {
            snapshot.folds.validate(&self.ctx())?;
        }
        let gutter = self.gutter(width, !signs.is_empty());
        let decorations = decorated(self, snapshot.runs);
        let mut hidden = rows::hidden(decorations.iter().map(|(_, run)| run));
        hidden.extend(rows::hidden_spans(&view.spans, self.origin()));
        // Source facts already projected these rows with the latest conceal.
        // Virtual cells, new signs or expired spans require fresh geometry.
        let rows = if facts_gutter == gutter
            && snapshot.lines.is_empty()
            && !prepared.is_empty()
        {
            prepared
        } else {
            rows::build(
                &self.shared_text(),
                width - gutter,
                &self.pane.options.values,
                &hidden,
                rows::Near::new(cursor, requested_top, height, 0),
                range,
                (&snapshot.lines, &snapshot.folds.items),
            )
        };
        let first = rows::top(
            &rows,
            cursor,
            requested_top,
            height,
            at_of(self.pane.options.values.scrolloff),
        );
        let top = rows::top_byte(text, &rows[first]);
        self.pane.layout.painted_top(
            top + self.origin(),
            focused && !self.chrome.focused(),
        );
        let mut layers = decorations;
        layers.extend(self.row_tokens(
            &rows,
            first,
            height,
            snapshot.tokens,
            snapshot.token_range,
        ));
        let served = served_layers(self, layers, &view.spans);
        let mut frame = Frame {
            status: self.status_row(cols, cursor, &view.status),
            shape: view.shape,
            ..Frame::default()
        };
        let mapping = draw_rows(
            self,
            &mut frame,
            rows,
            first,
            (width - gutter, height, gutter),
            (&served, &signs),
        );
        crate::folds::paint_column(
            &mut frame,
            &mapping,
            &snapshot.folds,
            view_options::fold_width(&self.pane.options.values, width),
            &self.theme.values,
        );
        self.finish_rows(
            &mut frame,
            mapping,
            (cols, height),
            gutter,
            top,
            snapshot.folds,
        )?;
        Ok(frame)
    }

    /// The same text, for rows that make their cells from it later.
    fn shared_text(&self) -> Rc<String> {
        self.laid.as_ref().map_or_else(Rc::default, |laid| laid.text.clone())
    }

    fn empty_frame(&self, cols: u16) -> Result<Frame, Error> {
        self.pane.layout.record(None)?;
        Ok(Frame { status: self.status_row(cols, 0, ""), ..Frame::default() })
    }

    fn gutter(&self, width: usize, any_signs: bool) -> usize {
        let sign_column = self.pane.options.show_columns
            && crate::signs::shown(&self.pane.options.values, any_signs)
            && width
                > view_options::fold_width(&self.pane.options.values, width)
                    + 1;
        self.pane.layout.signs.set(sign_column);
        self.pane.options.width(
            self.laid.as_ref().map_or(1, |laid| laid.line_count),
            width,
            sign_column,
        )
    }

    fn row_tokens(
        &self,
        rows: &[rows::Row],
        first: usize,
        height: usize,
        cached: Vec<(u64, display::Run)>,
        cached_range: Option<(usize, usize)>,
    ) -> Vec<(u64, display::Run)> {
        let bytes: Vec<_> = rows[first..]
            .iter()
            .take(height)
            .filter(|row| row.placement.is_none() && row.folded == 0)
            .map(|row| (row.at, row.end))
            .collect();
        let range = crate::token_range(self.text(), &bytes);
        if self.expiring
            || cached_range.is_some_and(|cached| {
                range.0 >= cached.0 && range.1 <= cached.1
            })
        {
            return cached;
        }
        self.timed(Timed::Tokens, || self.tokens(&bytes)).0
    }

    fn source_ranges(
        &self,
        requested_top: usize,
        cursor: usize,
        height: usize,
        folds: &[reovim_client_api::folds::Closed],
    ) -> ((usize, usize), (usize, usize)) {
        let margin = at_of(self.pane.options.values.scrolloff).min(height / 2);
        let source = |rows| {
            source_range(
                self.text(),
                requested_top,
                cursor,
                rows,
                margin,
                folds,
            )
        };
        let range = source(height * 2);
        let look_range =
            if self.pane.options.values.wrap { range } else { source(height) };
        (range, look_range)
    }

    fn source_geometry(
        &self,
        cols: u16,
        size: (usize, usize),
        range: (usize, usize),
        look_range: (usize, usize),
        folds: crate::folds::Snapshot,
    ) -> Result<(crate::retained::Snapshot, Vec<rows::Row>), Error> {
        let mut prepared =
            self.prepare_facts(cols, size, range, &folds, Vec::new());
        let snapshot = self.presentation(
            cols,
            size,
            range,
            look_range,
            folds,
            &mut prepared,
        )?;
        Ok((snapshot, prepared))
    }

    pub(super) fn prepare_facts(
        &self,
        cols: u16,
        (width, height): (usize, usize),
        range: (usize, usize),
        folds: &crate::folds::Snapshot,
        mut hidden: Vec<(usize, usize)>,
    ) -> Vec<rows::Row> {
        let Some(view) = self.pane.shown.as_ref() else { return Vec::new() };
        hidden.extend(rows::hidden_spans(&view.spans, self.origin()));
        let gutter = self.gutter(width, self.pane.layout.signs.get());
        let cursor = self.local_at(view.cursor);
        let requested_top =
            self.pane.layout.initial(view).saturating_sub(self.origin());
        let rows = rows::build(
            &self.shared_text(),
            width - gutter,
            &self.pane.options.values,
            &hidden,
            rows::Near::new(cursor, requested_top, height, 0),
            range,
            (&[], &folds.items),
        );
        let first = rows::top(
            &rows,
            cursor,
            requested_top,
            height,
            at_of(self.pane.options.values.scrolloff),
        );
        let top = rows::top_byte(self.text(), &rows[first]);
        let mapping =
            rows.iter().skip(first).take(height).cloned().map(Some).collect();
        if let Some(projection) =
            self.projection(mapping, (cols, height), gutter, top, folds.clone())
        {
            self.pane.layout.prepare(projection);
        }
        rows
    }

    fn projection(
        &self,
        rows: Vec<Option<rows::Row>>,
        (cols, height): (u16, usize),
        gutter: usize,
        top: usize,
        folds: crate::folds::Snapshot,
    ) -> Option<crate::layout::Projection> {
        let view = self.pane.shown.as_ref().expect("draw follows a View");
        let laid = self.laid.as_ref().filter(|laid| laid.rd == view.over)?;
        let head =
            if laid.history { laid.head } else { laid.generation.unwrap_or(0) };
        Some(crate::layout::Projection {
            stamp: reovim_client_api::windows::pointer_rows::Stamp {
                over: view.over,
                head,
                mapping: 0,
            },
            view: view.clone(),
            size: reovim_client_api::window::Size {
                cols: u64::from(cols),
                rows: as64(height),
            },
            options: self.pane.options.source.map_or(crate::NONE, |(rd, _)| rd),
            values: self.pane.options.values.clone(),
            scrollbar: self.pane.options.scrollbar
                && self.pane.layout.editing.get(),
            scrollbar_rd: self.pane.options.scrollbar_rd,
            text: laid.text.clone(),
            generation: laid.generation,
            tracked: laid.tracked,
            utf8: laid.utf8,
            total: laid.line_count,
            origin: self.origin(),
            first: self.first_line(),
            gutter,
            top,
            left: self.pane.layout.left.get(),
            rows,
            folds,
        })
    }

    fn finish_rows(
        &self,
        frame: &mut Frame,
        rows: Vec<Option<rows::Row>>,
        (cols, height): (u16, usize),
        gutter: usize,
        top: usize,
        folds: crate::folds::Snapshot,
    ) -> Result<(), Error> {
        self.pane
            .layout
            .drawn_cursor
            .set(Some((u64::from(frame.cursor.0), u64::from(frame.cursor.1))));
        let projection =
            self.projection(rows, (cols, height), gutter, top, folds);
        self.pane.layout.record(projection)?;
        if self.pane.options.scrollbar && self.pane.layout.editing.get() {
            crate::scrollbar::paint(
                frame,
                cols,
                cell(height),
                self.pane.layout.painted_metrics(),
                &self.theme.values,
            );
        }
        Ok(())
    }
}

struct Layer {
    run: display::Run,
    line_end: bool,
    edges: (u8, u8),
}

fn served_layers(
    tui: &Tui,
    mut layers: Vec<(u64, display::Run)>,
    spans: &[reovim_client_api::window::Span],
) -> Vec<Layer> {
    layers.sort_by_key(|(priority, _)| *priority);
    let mut served: Vec<_> = layers
        .into_iter()
        .map(|(_, run)| Layer { run, line_end: true, edges: (0, 0) })
        .collect();
    served.extend(spans.iter().map(|span| {
        let selection = sgr::selection_edges(span.style);
        Layer {
            run: display::Run {
                from: span.from.saturating_sub(tui.origin() as u64),
                to: span.to.saturating_sub(tui.origin() as u64),
                style: tui.theme.values.look(span.style),
            },
            line_end: selection.is_some() || span.style == sgr::MATCH,
            edges: selection.unwrap_or_default(),
        }
    }));
    served
}

fn paint_row(
    tui: &Tui,
    frame: &mut Frame,
    row: &rows::Row,
    width: usize,
    served: &[Layer],
    current: usize,
    clip: rows::horizontal::Clip,
) {
    let values = &tui.pane.options.values;
    let columns = tui.pane.options.color_columns();
    let theme = &tui.theme.values;
    let cursorline =
        values.cursorline && row.line == current && row.placement.is_none();
    let mut normal = crate::theme::normal(theme);
    if tui.geometry.panel(tui.pane.window) {
        normal = look::over(normal, theme.look(sgr::PANEL_BACKGROUND));
    }
    let background = look::over(
        normal,
        if cursorline { theme.look(sgr::CURSORLINE) } else { 0 },
    );
    let mark = rows::text_mark(values);
    let marked = row.indent > 0 && !mark.is_empty();
    let mut text = String::new();
    let mut styles = alloc::vec![background; row.indent];
    if marked {
        text.push_str(mark);
        styles[0] = look::over(background, theme.look(sgr::DIM));
    }
    text.extend(core::iter::repeat_n(' ', row.indent - usize::from(marked)));
    let mut column = row.indent;
    let mut virtuals = false;
    let start = clip.text_start();
    let (before, glyphs) = row.painted_from(start);
    let limit = width - usize::from(clip.last);
    if clip.first {
        text.push('‹');
        styles.push(look::over(background, theme.look(sgr::DIM)));
        column += 1;
    }
    if before > start {
        text.push(' ');
        styles.push(background);
        column += 1;
    }
    for glyph in glyphs {
        if column + glyph.width > limit {
            break;
        }
        virtuals |= glyph.origin != rows::Origin::Source;
        let style = theme.look(glyph.meaning) | glyph.attrs;
        let style = if glyph.origin == rows::Origin::Source {
            resolved(glyph.at, style, served, glyph.ending, glyph.tab)
        } else {
            style
        };
        if glyph.origin == rows::Origin::Source
            && row.line != current
            && style & look::HIDDEN != 0
        {
            continue;
        }
        let base = if glyph.origin == rows::Origin::Source
            && columns.contains(&as64(glyph.column + 1))
        {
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
    if clip.last {
        text.extend(core::iter::repeat_n(' ', limit.saturating_sub(column)));
        styles.resize(limit, background);
        text.push('›');
        styles.push(look::over(background, theme.look(sgr::DIM)));
    }
    let columns = if row.placement.is_none() && (!virtuals || row.addressable) {
        columns
    } else {
        &[]
    };
    if cursorline
        || !columns.is_empty()
        || crate::theme::colored_background(normal)
    {
        let start = padding_column(
            tui,
            row,
            styles.len() - row.indent + clip.left,
            virtuals,
        );
        pad(&mut text, &mut styles, (width, start), background, columns, theme);
    }
    let ending = if styles.len() < width && row.placement.is_none() {
        resolved(row.end, background, served, row.line_end(), None)
    } else {
        0
    };
    styles.push(ending);
    frame.runs.push(crate::coalesced(&text, &styles));
    frame.lines.push(text);
}
fn padding_column(
    tui: &Tui,
    row: &rows::Row,
    painted: usize,
    virtuals: bool,
) -> usize {
    if !virtuals && (row.first || row.glyphs().next().is_some()) {
        return row.glyphs().next().map_or(0, |g| g.column) + painted;
    }
    let tabstop = crate::at_of(tui.pane.options.values.tabstop);
    let source =
        row.glyphs().filter(|g| g.origin == rows::Origin::Source).last();
    let column = source.map_or_else(
        || {
            let at = row.end.min(tui.text().len());
            let at = at
                - usize::from(
                    at == tui.text().len() && tui.text().ends_with('\n'),
                );
            tui.text()[..at]
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .chars()
                .fold(0, |cell, c| crate::next_cell(cell, c, tabstop))
        },
        |g| {
            if tui.text().as_bytes().get(g.at) == Some(&b'\t') {
                crate::next_cell(g.column, '\t', tabstop)
            } else {
                g.column + g.width
            }
        },
    );
    column
        + row
            .glyphs()
            .filter(|g| g.origin == rows::Origin::Eol)
            .map(|g| g.width)
            .sum::<usize>()
}

fn resolved(
    at: usize,
    mut style: u64,
    layers: &[Layer],
    ending: bool,
    tab: Option<(u8, u8)>,
) -> u64 {
    let at = as64(at);
    for Layer { run, line_end, edges } in layers {
        if run.from <= at
            && at < run.to
            && run.style != 0
            && (!ending || *line_end)
            && tab.is_none_or(|(before, after)| {
                (at != run.from || before >= edges.0)
                    && (at + 1 != run.to || after >= edges.1)
            })
        {
            style = look::over(style, run.style);
        }
    }
    style
}

fn pad(
    text: &mut String,
    styles: &mut Vec<u64>,
    (width, mut column): (usize, usize),
    background: u64,
    columns: &[u64],
    theme: &sgr::Theme,
) {
    while styles.len() < width {
        let style = if columns.contains(&as64(column + 1)) {
            look::over(background, theme.look(sgr::COLORCOLUMN))
        } else {
            background
        };
        text.push(' ');
        styles.push(style);
        column += 1;
    }
}

fn draw_rows(
    tui: &Tui,
    frame: &mut Frame,
    rows: Vec<rows::Row>,
    first: usize,
    (width, height, gutter): (usize, usize, usize),
    (served, signs): (&[Layer], &[reovim_client_api::looks::Sign]),
) -> Vec<Option<rows::Row>> {
    let mut mapping = Vec::new();
    let view = tui.pane.shown.as_ref().expect("draw follows a View");
    let cursor = boundary(tui.text(), tui.local_at(view.cursor));
    let current = view_options::line_at(tui.text(), cursor);
    let cursor_row = rows::containing(&rows, cursor);
    let options = &tui.pane.options.values;
    let tab = view.shape != BAR && tui.text()[cursor..].starts_with('\t');
    let span = rows[cursor_row].cursor_span(cursor, tab);
    let left = if options.wrap {
        0
    } else {
        rows::horizontal::follow(
            &rows[cursor_row],
            span,
            tui.pane.layout.left.get(),
            width,
            at_of(options.side_margin),
        )
    };
    tui.pane.layout.left.set(left);
    let fold_width = view_options::fold_width(options, width + gutter);
    for (index, row) in rows.into_iter().enumerate().skip(first).take(height) {
        if frame.lines.len() >= height {
            break;
        }
        let on = frame.lines.len();
        let clip = if options.wrap && row.placement.is_none() && row.folded == 0
        {
            rows::horizontal::Clip::default()
        } else {
            rows::horizontal::Clip::new(
                &row,
                left,
                width,
                (cursor_row == index).then_some(span),
            )
        };
        paint_row(tui, frame, &row, width, served, current, clip);
        if cursor_row == index {
            frame.cursor =
                (cell(on), cell(span.0.saturating_sub(left).min(width - 1)));
        }
        let sign_width = usize::from(tui.pane.layout.signs.get());
        let line = (row.line + tui.first_line()).saturating_sub(1) as u64;
        let sign = signs.iter().find(|sign| {
            tui.pane.options.show_columns && row.first && sign.line == line
        });
        number(
            tui,
            frame,
            &row,
            on,
            current,
            gutter.saturating_sub(sign_width + fold_width),
            sign,
        );
        if sign_width > 0 {
            crate::signs::paint(frame, on, sign, &tui.theme.values);
        }
        mapping.push(row.placement.is_none().then_some(row));
    }
    mapping
}

fn number(
    tui: &Tui,
    frame: &mut Frame,
    row: &rows::Row,
    on: usize,
    current: usize,
    gutter: usize,
    sign: Option<&reovim_client_api::looks::Sign>,
) {
    if let Some(sign) =
        sign.filter(|_| crate::signs::in_number(&tui.pane.options.values))
    {
        crate::signs::number(frame, on, sign, gutter, &tui.theme.values);
        return;
    }
    if row.first {
        view_options::numbered(
            frame,
            on,
            (row.line + tui.first_line(), current + tui.first_line(), gutter),
            &tui.pane.options,
            &tui.theme.values,
        );
        return;
    }
    let mark = &tui.pane.options.values.continuation_mark;
    if gutter > 0 && row.placement.is_none() && !mark.is_empty() {
        let left = gutter.saturating_sub(2);
        let label = alloc::format!(
            "{}{mark}{}",
            " ".repeat(left),
            " ".repeat(gutter - left - 1)
        );
        view_options::prefix(frame, on, &label, sgr::DIM, &tui.theme.values);
    } else {
        view_options::empty_gutters(frame, on, gutter, &tui.theme.values);
    }
}

pub fn source_range(
    text: &str,
    top: usize,
    cursor: usize,
    height: usize,
    margin: usize,
    folds: &[reovim_client_api::folds::Closed],
) -> (usize, usize) {
    let range = crate::folds::surrounding(
        text,
        top,
        margin,
        height + margin - 1,
        folds,
    );
    if (range.0..range.1).contains(&cursor)
        || range.1 == text.len() && cursor == text.len()
    {
        return range;
    }
    crate::folds::surrounding(
        text,
        cursor,
        height + margin - 1,
        height + margin - 1,
        folds,
    )
}

fn decorated(
    tui: &Tui,
    runs: Vec<reovim_client_api::looks::Look>,
) -> Vec<(u64, display::Run)> {
    runs.into_iter()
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

#[cfg(test)]
mod tests;
