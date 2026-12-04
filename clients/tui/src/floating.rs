//! Float decoration and cell-safe layering of already projected lines.

use crate::{Frame, as64, coalesced, look, width};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::display;
use reovim_client_api::windows::{geometry::Rect, window_looks::Decoration};
use reovim_client_api::{window, windows::window_looks};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, ops};

pub fn decorate(
    ctx: &dyn Calls,
    mut area: Rect,
    mut frame: Frame,
    cols: u16,
    rows: u16,
    base: u64,
) -> Result<(Rect, Frame), Error> {
    let value = decoration(ctx, area.window)?;
    let size = reovim_client_api::window::Size {
        cols: u64::from(cols),
        rows: u64::from(rows),
    };
    if border(&value, &size) == 0 {
        return Ok((area, frame));
    }
    let look = look::over(base, value.look);
    let cols = crate::at_of(area.cols);
    let mut lines = Vec::new();
    let mut runs = Vec::new();
    let top = horizontal(&value, cols, true, look);
    lines.push(top.text);
    runs.push(top.runs);
    for row in 0..crate::at_of(area.rows) {
        let line = bordered(&frame, row, cols, &value, look);
        lines.push(line.text);
        runs.push(line.runs);
    }
    let bottom = horizontal(&value, cols, false, look);
    lines.push(bottom.text);
    runs.push(bottom.runs);
    frame.lines = lines;
    frame.runs = runs;
    frame.cursor.0 += 1;
    frame.cursor.1 += 1;
    area.row -= 1;
    area.col -= 1;
    area.rows += 2;
    area.cols += 2;
    Ok((area, frame))
}

fn horizontal(
    value: &Decoration,
    cols: usize,
    top: bool,
    look: u64,
) -> display::Line {
    let (left, fill, right) = if top { (0, 1, 2) } else { (6, 5, 4) };
    let text = alloc::format!(
        "{}{}{}",
        value.border[left],
        value.border[fill].repeat(cols),
        value.border[right]
    );
    let mut line = styled(text, look);
    if top && !value.title.is_empty() {
        let title = crate::shown(&value.title, cols);
        overlay(&mut line, &styled(title, look), 1);
    }
    line
}

fn bordered(
    frame: &Frame,
    row: usize,
    cols: usize,
    value: &Decoration,
    look: u64,
) -> display::Line {
    let mut line = styled(
        alloc::format!(
            "{}{}{}",
            value.border[7],
            " ".repeat(cols),
            value.border[3]
        ),
        look,
    );
    let text = frame.lines.get(row).cloned().unwrap_or_default();
    let runs = frame.runs.get(row).cloned().unwrap_or_default();
    let inner =
        crate::composition::pane_line(&text, &runs, crate::cell(cols), 0);
    overlay(&mut line, &inner, 1);
    line
}

fn styled(text: String, style: u64) -> display::Line {
    let runs =
        alloc::vec![display::Run { from: 0, to: as64(text.len()), style }];
    display::Line { text, runs }
}

pub fn overlay(line: &mut display::Line, above: &display::Line, column: usize) {
    let mut grid = cells(line);
    let above = cells(above);
    if column >= grid.len() {
        return;
    }
    let end = column.saturating_add(above.len()).min(grid.len());
    clear_boundary(&mut grid, column);
    clear_boundary(&mut grid, end);
    for (target, source) in grid[column..end].iter_mut().zip(above) {
        *target = source;
    }
    let mut text = String::new();
    let mut styles = Vec::new();
    for (glyph, style) in grid {
        styles.push(style);
        if glyph != '\0' {
            text.push(glyph);
        }
    }
    styles.push(0);
    line.runs = coalesced(&text, &styles);
    line.text = text;
}

const fn clear_boundary(cells: &mut [(char, u64)], column: usize) {
    if column == 0 || column >= cells.len() || cells[column].0 != '\0' {
        return;
    }
    cells[column - 1].0 = ' ';
    cells[column].0 = ' ';
}

fn cells(line: &display::Line) -> Vec<(char, u64)> {
    let mut result = Vec::new();
    for (byte, glyph) in line.text.char_indices() {
        let style = line
            .runs
            .iter()
            .filter(|run| run.from <= as64(byte) && as64(byte) < run.to)
            .fold(0, |style, run| look::over(style, run.style));
        result.push((glyph, style));
        result.extend(core::iter::repeat_n(
            ('\0', style),
            width(glyph).saturating_sub(1),
        ));
    }
    result
}

#[cfg(test)]
#[path = "floating_tests.rs"]
mod tests;

pub fn decoration(
    ctx: &dyn Calls,
    window: Rd,
) -> Result<window_looks::Decoration, Error> {
    decode(&ops::bytes(ctx, cell::resolve(ctx, window, "decoration")?)?)
}

pub fn border(
    decoration: &window_looks::Decoration,
    size: &window::Size,
) -> u64 {
    u64::from(!decoration.border.is_empty() && size.cols >= 3 && size.rows >= 3)
}

impl crate::Tui {
    pub(super) fn compose_chrome_and_floats(
        &mut self,
        frame: &mut Frame,
        cols: u16,
        rows: u16,
        targets: &mut Vec<crate::pointer::Area>,
    ) -> Result<(), Error> {
        let focused = self.geometry.focused(&self.ctx())?.window;
        let keyboard = self.chrome.keyboard_float().unwrap_or(focused);
        let mut floats = Vec::new();
        for area in self.float_areas()? {
            self.select(area.window)?;
            self.lay()?;
            let source = self.laid_out(
                crate::cell(crate::at_of(area.cols)),
                crate::cell(crate::at_of(area.rows)).saturating_add(1),
                area.window == keyboard,
            )?;
            let base = self.chrome.float_base(area.window, &self.theme.values);
            let inner = area.clone();
            let (area, source) =
                decorate(&self.ctx(), area, source, cols, rows, base)?;
            let border = inner.col - area.col;
            self.pointer_float(inner, border, targets)?;
            floats.push((area, source, base));
        }
        if let Some((_, source, _)) =
            floats.iter().find(|f| f.0.window == focused)
        {
            frame.status.clone_from(&source.status);
        }
        self.select(focused)?;
        self.refresh_ruler(frame, cols)?;
        if rows == 1 {
            frame.status.clear();
        }
        self.chrome.compose(frame, cols, rows, &self.theme.values);
        paint_floats(frame, floats, (cols, rows), keyboard);
        Ok(())
    }
}

fn paint_floats(
    frame: &mut Frame,
    floats: Vec<(Rect, Frame, u64)>,
    size: (u16, u16),
    keyboard: Rd,
) {
    for (area, source, base) in floats {
        paint(frame, &source, &area, size, base);
        if area.window == keyboard {
            frame.cursor = (
                crate::cell(crate::at_of(area.row)) + source.cursor.0,
                crate::cell(crate::at_of(area.col)) + source.cursor.1,
            );
            frame.shape = source.shape;
        }
    }
}

fn paint(
    frame: &mut Frame,
    source: &Frame,
    area: &Rect,
    size: (u16, u16),
    base: u64,
) {
    frame.lines.resize(usize::from(size.1), String::new());
    frame.runs.resize(usize::from(size.1), Vec::new());
    for local in 0..crate::at_of(area.rows) {
        paint_row(frame, source, area, local, size.0, base);
    }
}

fn paint_row(
    frame: &mut Frame,
    source: &Frame,
    area: &Rect,
    local: usize,
    cols: u16,
    base: u64,
) {
    let row = crate::at_of(area.row) + local;
    let Some(text) = frame.lines.get_mut(row) else { return };
    let mut line =
        crate::composition::pane_line(text, &frame.runs[row], cols, 0);
    let text = source.lines.get(local).map_or("", String::as_str);
    let runs = source.runs.get(local).map_or(&[][..], Vec::as_slice);
    let above = crate::composition::pane_line(
        text,
        runs,
        crate::cell(crate::at_of(area.cols)),
        base,
    );
    overlay(&mut line, &above, crate::at_of(area.col));
    frame.lines[row] = line.text;
    frame.runs[row] = line.runs;
}
