//! Watched presentation options, cached between changes.

use alloc::format;
use alloc::string::{String, ToString};
use reovim_client_api::NONE;
use reovim_client_api::chrome::{regions, view_options};
use reovim_kernel_interface::{Calls, Error, Event, Handle, Kind, Rd, Rights};
use reovim_sdk::{cell, decode, ops};

pub struct Options {
    context: Rd,
    h: Handle,
    source: Option<(Rd, Handle, Handle)>,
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

    pub fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let context = cell::resolve(ctx, dev, "windows/0/context")?;
        let _watching = ops::watch(ctx, context)?;
        Ok(Self {
            context,
            h: ctx.open(context, Rights::READ)?,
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
        let Some((rd, h, _)) = self.source else {
            return Ok(context_changed);
        };
        if !context_changed && !changed(rd) {
            return Ok(false);
        }
        let values = view_options::Call(&mut ctx, h).snapshot()?;
        self.values = values;
        Ok(true)
    }

    fn bind(&mut self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.source.is_some_and(|(old, _, _)| old == rd) {
            return Ok(());
        }
        if let Some((_, h, watching)) = self.source.take() {
            ops::shut(ctx, &[h, watching]);
        }
        self.values = view_options::Values::default();
        if rd == NONE {
            return Ok(());
        }
        let h = ctx.open(rd, Rights::READ)?;
        let watching = match ops::watch(ctx, rd) {
            Ok(watching) => watching,
            Err(error) => {
                ops::shut(ctx, &[h]);
                return Err(error);
            }
        };
        self.source = Some((rd, h, watching));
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
