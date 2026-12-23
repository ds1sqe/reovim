//! Compose existing pane Frames without reimplementing text projection.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::display;
use reovim_client_api::windows::geometry::Rect;
use reovim_kernel_interface::Error;

use crate::{Frame, Tui, as64, cell, look, theme};

struct Piece {
    area: Rect,
    frame: Rc<Frame>,
}

impl Tui {
    pub(super) fn compose_panes(
        &mut self,
        cols: u16,
        height: u16,
    ) -> Result<
        (Frame, Vec<crate::pointer::Area>, Vec<crate::geometry::Edge>),
        Error,
    > {
        let (areas, edges) = self.tiled()?;
        let mut targets = Vec::new();
        if areas.len() == 1
            && areas[0].cols == u64::from(cols)
            && areas[0].rows == u64::from(height)
        {
            let focused = self.pane.window == areas[0].window;
            self.select(areas[0].window)?;
            let projected = self.tile(cols, height, focused)?;
            let frame = single_frame(&mut self.pane.last_tile, projected);
            self.pointer_tile(areas[0].clone(), &mut targets);
            return Ok((frame, targets, edges));
        }
        let current = self.geometry.focused(&self.ctx())?.window;
        let focused = areas
            .iter()
            .find(|area| area.window == current)
            .or_else(|| areas.first())
            .ok_or(Error::Gone)?
            .window;
        let mut pieces = Vec::new();
        for area in areas {
            self.select(area.window)?;
            let projected = self.tile(
                cell(crate::at_of(area.cols)),
                cell(crate::at_of(area.rows)),
                area.window == current,
            )?;
            let frame = projected.map_or_else(
                || self.pane.last_tile.clone().unwrap_or_default(),
                Rc::new,
            );
            self.pane.last_tile = Some(frame.clone());
            self.pointer_tile(area.clone(), &mut targets);
            pieces.push(Piece { area, frame });
        }
        self.select(focused)?;
        if !self.pane.view_failed {
            let restored = self.lay();
            self.outcome("restore window", focused, restored);
        }
        let active = pieces
            .iter()
            .find(|piece| piece.area.window == focused)
            .ok_or(Error::Gone)?;
        let mut frame = Frame {
            cursor: (
                cell(crate::at_of(active.area.row)) + active.frame.cursor.0,
                cell(crate::at_of(active.area.col)) + active.frame.cursor.1,
            ),
            shape: active.frame.shape,
            status: active.frame.status.clone(),
            ..Frame::default()
        };
        let base = theme::normal(&self.theme.values);
        for row in 0..height {
            let line = compose_row(&pieces, u64::from(row), cols, base);
            frame.lines.push(line.text);
            frame.runs.push(line.runs);
        }
        Ok((frame, targets, edges))
    }

    fn tile(
        &mut self,
        cols: u16,
        height: u16,
        focused: bool,
    ) -> Result<Option<Frame>, Error> {
        if self.pane.view_failed {
            return Ok(None);
        }
        self.pane.options.show_columns =
            focused || !self.pane.options.columns.focus_only;
        let result = self.lay().and_then(|()| {
            self.laid_out(cols, height.saturating_add(1), focused)
        });
        if let Err(error @ (Error::Busy | Error::Stale)) = result
            && crate::folds::preparing(&self.ctx(), self.pane.window)?
        {
            return Err(error);
        }
        let window = self.pane.window;
        Ok(self.outcome("draw window", window, result))
    }
}

// Keep the original pane before chrome or floats paint over it. A keystroke
// usually changes one row. Reuse the retained storage for unchanged rows.
fn single_frame(
    retained: &mut Option<Rc<Frame>>,
    frame: Option<Frame>,
) -> Frame {
    let previous = retained.get_or_insert_with(Rc::default);
    let Some(frame) = frame else { return (**previous).clone() };
    let held = Rc::make_mut(previous);
    remember_rows(&mut held.lines, &frame.lines);
    remember_rows(&mut held.runs, &frame.runs);
    held.status.clone_from(&frame.status);
    held.cursor = frame.cursor;
    held.shape = frame.shape;
    frame
}

fn remember_rows<T: Clone + Default + PartialEq>(
    held: &mut Vec<T>,
    rows: &[T],
) {
    held.resize_with(rows.len(), T::default);
    for (prior, row) in held.iter_mut().zip(rows) {
        if prior != row {
            prior.clone_from(row);
        }
    }
}

fn compose_row(
    pieces: &[Piece],
    row: u64,
    cols: u16,
    base: u64,
) -> display::Line {
    let mut visible: Vec<_> = pieces
        .iter()
        .filter(|piece| {
            piece.area.row <= row && row < piece.area.row + piece.area.rows
        })
        .collect();
    visible.sort_by_key(|piece| piece.area.col);
    let mut line = display::Line { text: String::new(), runs: Vec::new() };
    let mut column = 0;
    for piece in visible {
        separators(&mut line, pieces, row, column, piece.area.col, base);
        let local = crate::at_of(row - piece.area.row);
        let text = piece.frame.lines.get(local).map_or("", String::as_str);
        let runs = piece.frame.runs.get(local).map_or(&[][..], Vec::as_slice);
        let width = cell(crate::at_of(piece.area.cols));
        append(&mut line, pane_line(text, runs, width, base));
        column = piece.area.col + piece.area.cols;
    }
    separators(&mut line, pieces, row, column, u64::from(cols), base);
    line
}

pub fn pane_line(
    text: &str,
    runs: &[display::Run],
    width: u16,
    base: u64,
) -> display::Line {
    let mut line = crate::chrome::painted_line(text, runs, base, width);
    let cells =
        line.text.chars().fold(0, |cell, c| crate::next_cell(cell, c, 8));
    let style = runs
        .iter()
        .filter(|run| run.from <= as64(text.len()) && as64(text.len()) < run.to)
        .fold(base, |style, run| look::over(style, run.style));
    let start = as64(line.text.len());
    line.text.push_str(&" ".repeat(usize::from(width).saturating_sub(cells)));
    if style != 0 && start < as64(line.text.len()) {
        line.runs.push(display::Run {
            from: start,
            to: as64(line.text.len()),
            style,
        });
    }
    line
}

fn append(line: &mut display::Line, piece: display::Line) {
    let offset = as64(line.text.len());
    line.text.push_str(&piece.text);
    line.runs.extend(piece.runs.into_iter().map(|run| display::Run {
        from: run.from + offset,
        to: run.to + offset,
        style: run.style,
    }));
}

fn separators(
    line: &mut display::Line,
    pieces: &[Piece],
    row: u64,
    from: u64,
    to: u64,
    base: u64,
) {
    let start = as64(line.text.len());
    if pieces
        .iter()
        .all(|p| to <= p.area.col || row >= p.area.row + p.area.rows)
    {
        // Reserved tool cells lie outside the split tree. A pane keeps one
        // column on a terminal that has none.
        let cells = crate::at_of(to.saturating_sub(from));
        line.text.extend(core::iter::repeat_n(' ', cells));
    } else {
        for col in from..to {
            line.text.push(separator(pieces, row, col));
        }
    }
    if base != 0 && start < as64(line.text.len()) {
        line.runs.push(display::Run {
            from: start,
            to: as64(line.text.len()),
            style: base,
        });
    }
}

fn separator(pieces: &[Piece], row: u64, col: u64) -> char {
    let above = row.checked_sub(1).is_some_and(|row| gap(pieces, row, col));
    let below = gap(pieces, row + 1, col);
    let left = col.checked_sub(1).is_some_and(|col| gap(pieces, row, col));
    let right = gap(pieces, row, col + 1);
    match (above, below, left, right) {
        (true, true, true, true) => '┼',
        (true, true, true, false) => '┤',
        (true, true, false, true) => '├',
        (true, false, true, true) => '┴',
        (false, true, true, true) => '┬',
        (true, _, _, _) | (_, true, _, _) => '│',
        (_, _, true, _) | (_, _, _, true) => '─',
        _ => isolated(pieces, col),
    }
}

fn isolated(pieces: &[Piece], col: u64) -> char {
    if pieces.iter().any(|piece| {
        piece.area.col == col + 1 || piece.area.col + piece.area.cols == col
    }) {
        '│'
    } else {
        '─'
    }
}

fn gap(pieces: &[Piece], row: u64, col: u64) -> bool {
    let inside = pieces.iter().any(|piece| {
        row < piece.area.row + piece.area.rows
            && col < piece.area.col + piece.area.cols
    });
    inside
        && !pieces.iter().any(|piece| {
            piece.area.row <= row
                && row < piece.area.row + piece.area.rows
                && piece.area.col <= col
                && col < piece.area.col + piece.area.cols
        })
}
