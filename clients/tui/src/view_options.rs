//! Watched presentation options, cached between changes.

use alloc::format;
use alloc::string::{String, ToString};
use reovim_client_api::NONE;
use reovim_client_api::chrome::{regions, view_options};
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd};
use reovim_sdk::{cell, decode, ops};

pub struct Columns {
    rd: Rd,
    handle: Handle,
    pub focus_only: bool,
}

pub struct Options {
    context: Rd,
    h: Handle,
    pub source: Option<(Rd, Handle)>,
    folds: Option<(Rd, Handle)>,
    started: bool,
    pub values: view_options::Values,
    pub scrollbar: bool,
    pub scrollbar_rd: Rd,
    scrollbar_h: Handle,
    pub columns: Columns,
    pub show_columns: bool,
}

impl Options {
    pub fn color_columns(&self) -> &[u64] {
        if self.show_columns { &self.values.colorcolumn } else { &[] }
    }

    pub fn width(&self, lines: usize, cols: usize, signs: bool) -> usize {
        gutter_width(&self.values, lines, cols, signs)
    }

    pub fn label(&self, line: usize, current: usize, width: usize) -> String {
        let number = if line == current && self.values.number
            || !self.values.relativenumber
        {
            line
        } else {
            line.abs_diff(current)
        };
        let digits = width.saturating_sub(1);
        let label = format!("{number:>digits$} ");
        label[label.len().saturating_sub(width)..].into()
    }

    pub fn open(ctx: &dyn Calls, window: Rd) -> Result<Self, Error> {
        let context = cell::resolve(ctx, window, "context")?;
        let root =
            cell::resolve(ctx, reovim_client::SELF, "dev/display/0/options")?;
        let scrollbar = ops::lookup(ctx, root, "scrollbar")?;
        let columns =
            ops::lookup(ctx, root, reovim_client_api::windows::FOCUSCOLUMNS)?;
        let handles = ops::watch_all(ctx, &[context, scrollbar, columns])?;
        Ok(Self {
            context,
            h: handles[0],
            source: None,
            folds: None,
            started: false,
            values: view_options::Values::default(),
            scrollbar: true,
            scrollbar_rd: scrollbar,
            scrollbar_h: handles[1],
            columns: Columns {
                rd: columns,
                handle: handles[2],
                focus_only: true,
            },
            show_columns: true,
        })
    }

    pub fn update(
        &mut self,
        mut ctx: &dyn Calls,
        events: &[Event],
    ) -> Result<bool, Error> {
        let first = !core::mem::replace(&mut self.started, true);
        let changed =
            |rd| events.iter().any(|e| e.rd == rd || e.kind == Kind::Overflow);
        let context_changed = first || changed(self.context);
        let scrollbar_changed = first || changed(self.scrollbar_rd);
        if scrollbar_changed {
            self.scrollbar = bool_value(&ops::whole(ctx, self.scrollbar_h)?)?;
        }
        let columns_changed = first || changed(self.columns.rd);
        if columns_changed {
            self.columns.focus_only =
                bool_value(&ops::whole(ctx, self.columns.handle)?)?;
        }
        if context_changed {
            self.bind_context(ctx)?;
        }
        let Some((rd, h)) = self.source else {
            return Ok(context_changed || scrollbar_changed || columns_changed);
        };
        if !context_changed && !changed(rd) {
            return Ok(scrollbar_changed || columns_changed);
        }
        let values = checked(view_options::Call(&mut ctx, h).snapshot()?)?;
        self.values = values;
        Ok(true)
    }

    fn bind_context(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let context: regions::Context = decode(&ops::whole(ctx, self.h)?)?;
        if bind(ctx, &mut self.source, context.options)? {
            self.values = view_options::Values::default();
        }
        bind(ctx, &mut self.folds, context.folds)?;
        Ok(())
    }

    pub fn close(self, ctx: &dyn Calls) {
        let mut handles =
            alloc::vec![self.h, self.scrollbar_h, self.columns.handle];
        handles.extend(self.source.map(|(_, h)| h));
        handles.extend(self.folds.map(|(_, h)| h));
        ops::shut(ctx, &handles);
    }
}

fn bind(
    ctx: &dyn Calls,
    source: &mut Option<(Rd, Handle)>,
    rd: Rd,
) -> Result<bool, Error> {
    if source.is_some_and(|(old, _)| old == rd) {
        return Ok(false);
    }
    if let Some((_, h)) = source.take() {
        ops::shut(ctx, &[h]);
    }
    if rd != NONE {
        *source = Some((rd, ops::watch(ctx, rd)?));
    }
    Ok(true)
}

pub const fn bool_value(bytes: &[u8]) -> Result<bool, Error> {
    match bytes.trim_ascii() {
        b"0" => Ok(false),
        b"1" => Ok(true),
        _ => Err(Error::Invalid),
    }
}

pub fn scrollbar(ctx: &dyn Calls) -> Result<bool, Error> {
    let rd = cell::resolve(
        ctx,
        reovim_client::SELF,
        "dev/display/0/options/scrollbar",
    )?;
    bool_value(&ops::bytes(ctx, rd)?)
}

pub const fn content_columns(cols: usize, scrollbar: bool) -> usize {
    if scrollbar && cols > 1 { cols - 1 } else { cols }
}

pub fn numbered(
    frame: &mut super::Frame,
    row: usize,
    (line, current, width): (usize, usize, usize),
    options: &Options,
    theme: &reovim_sdk::sgr::Theme,
) {
    if width == 0 {
        return;
    }
    let label = options.label(line, current, width);
    gutter(frame, row, &label, line == current, theme);
}

pub fn empty_gutters(
    frame: &mut super::Frame,
    first: usize,
    width: usize,
    theme: &reovim_sdk::sgr::Theme,
) {
    if width == 0 {
        return;
    }
    let label = " ".repeat(width);
    for row in first..frame.lines.len() {
        gutter(frame, row, &label, false, theme);
    }
}

fn gutter(
    frame: &mut super::Frame,
    row: usize,
    label: &str,
    held: bool,
    theme: &reovim_sdk::sgr::Theme,
) {
    let meaning = if held {
        reovim_sdk::sgr::NUMBER_CURRENT
    } else {
        reovim_sdk::sgr::NUMBER
    };
    prefix(frame, row, label, meaning, theme);
}

pub fn prefix(
    frame: &mut super::Frame,
    row: usize,
    label: &str,
    meaning: u64,
    theme: &reovim_sdk::sgr::Theme,
) {
    let width = super::as64(label.len());
    frame.lines[row].insert_str(0, label);
    for run in &mut frame.runs[row] {
        run.from += width;
        run.to += width;
    }
    frame.runs[row].insert(
        0,
        reovim_client_api::display::Run {
            from: 0,
            to: width,
            style: reovim_sdk::look::over(
                crate::theme::normal(theme),
                theme.look(meaning),
            ),
        },
    );
    if usize::from(frame.cursor.0) == row {
        let cells: usize = label.chars().map(reovim_client_api::width).sum();
        frame.cursor.1 += super::cell(cells);
    }
}

pub fn line_count(text: &str) -> usize {
    line_at(text, text.len()) - usize::from(text.ends_with('\n'))
}

/// The line `at` is on. A Plugin whose Buffer refused its text gives a
/// place past the end, which is on the last line.
pub fn line_at(text: &str, at: usize) -> usize {
    1 + text.bytes().take(at).filter(|&b| b == b'\n').count()
}

pub fn gutter_width(
    values: &view_options::Values,
    lines: usize,
    cols: usize,
    signs: bool,
) -> usize {
    let numbers = if values.number || values.relativenumber {
        (lines.to_string().len() + 1).max(4)
    } else {
        0
    };
    (numbers + usize::from(signs) + fold_width(values, cols))
        .min(cols.saturating_sub(1))
}

pub fn fold_width(values: &view_options::Values, cols: usize) -> usize {
    crate::at_of(values.foldcolumn).min(9).min(cols.saturating_sub(1))
}

pub fn checked(
    values: view_options::Values,
) -> Result<view_options::Values, Error> {
    if !values.continuation_mark.is_empty()
        && !reovim_client_api::single_cell(&values.continuation_mark)
    {
        return Err(Error::Invalid);
    }
    if values.side_margin > u64::from(u32::MAX) {
        return Err(Error::Invalid);
    }
    if !(1..=256).contains(&values.tabstop) || values.shiftwidth > 256 {
        return Err(Error::Invalid);
    }
    Ok(values)
}

#[test]
fn invalid_tab_settings_never_reach_division_in_source_geometry() {
    for (tabstop, shiftwidth) in [(0, 8), (257, 8), (8, 257)] {
        let values = view_options::Values {
            tabstop,
            shiftwidth,
            ..view_options::Values::default()
        };
        assert_eq!(checked(values), Err(Error::Invalid));
    }
}
