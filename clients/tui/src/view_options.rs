//! Watched presentation options, cached between changes.

use alloc::format;
use alloc::string::{String, ToString};
use reovim_client_api::NONE;
use reovim_client_api::chrome::{regions, view_options};
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd};
use reovim_sdk::{cell, decode, ops};

pub struct Options {
    context: Rd,
    h: Handle,
    source: Option<(Rd, Handle)>,
    started: bool,
    pub values: view_options::Values,
}

impl Options {
    pub fn width(&self, lines: usize, cols: usize) -> usize {
        gutter_width(&self.values, lines, cols)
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
        Ok(Self {
            context,
            h: ops::watch(ctx, context)?,
            source: None,
            started: false,
            values: view_options::Values::default(),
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
        if context_changed {
            let context: regions::Context = decode(&ops::whole(ctx, self.h)?)?;
            self.bind(ctx, context.options)?;
        }
        let Some((rd, h)) = self.source else {
            return Ok(context_changed);
        };
        if !context_changed && !changed(rd) {
            return Ok(false);
        }
        let values = view_options::Call(&mut ctx, h).snapshot()?;
        self.values = values;
        Ok(true)
    }

    pub fn close(self, ctx: &dyn Calls) {
        let mut handles = alloc::vec![self.h];
        handles.extend(self.source.map(|(_, h)| h));
        ops::shut(ctx, &handles);
    }

    fn bind(&mut self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.source.is_some_and(|(old, _)| old == rd) {
            return Ok(());
        }
        if let Some((_, h)) = self.source.take() {
            ops::shut(ctx, &[h]);
        }
        self.values = view_options::Values::default();
        if rd == NONE {
            return Ok(());
        }
        let h = ops::watch(ctx, rd)?;
        self.source = Some((rd, h));
        Ok(())
    }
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
    let width = super::as64(label.len());
    frame.lines[row].insert_str(0, label);
    for run in &mut frame.runs[row] {
        run.from += width;
        run.to += width;
    }
    let meaning = if held {
        reovim_sdk::sgr::NUMBER_CURRENT
    } else {
        reovim_sdk::sgr::NUMBER
    };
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
    if held && usize::from(frame.cursor.0) == row {
        frame.cursor.1 += super::cell(label.len());
    }
}

pub fn line_count(text: &str) -> usize {
    line_at(text, text.len()) - usize::from(text.ends_with('\n'))
}

pub fn line_at(text: &str, at: usize) -> usize {
    1 + text[..at].bytes().filter(|&b| b == b'\n').count()
}

pub fn gutter_width(
    values: &view_options::Values,
    lines: usize,
    cols: usize,
) -> usize {
    if !values.number && !values.relativenumber {
        return 0;
    }
    (lines.to_string().len() + 1).max(4).min(cols.saturating_sub(1))
}
