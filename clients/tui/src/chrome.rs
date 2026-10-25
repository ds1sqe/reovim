//! Attached chrome Views, with geometry owned by the drawer.

use super::{
    BAR, CHUNK, Calls, Error, Event, Frame, Handle, Kind, NONE, Rd, Rights,
    String, Vec, decode, encode, ops, shown, window,
};

pub struct Chrome {
    root: Rd,
    clock: Rd,
    bars: Vec<Bar>,
    started: bool,
}

struct Bar {
    role: String,
    root: Rd,
    view: Handle,
    size: Handle,
    told: Option<window::Size>,
    shown: window::View,
    source: Option<(Rd, Handle)>,
    text: String,
    timed: bool,
    deadline: u64,
}

impl Chrome {
    pub(super) fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let root = ops::lookup(ctx, dev, "regions")?;
        let _watching = ops::watch(ctx, root)?;
        Ok(Self {
            root,
            clock: ops::lookup(ctx, dev, "clock")?,
            bars: Vec::new(),
            started: false,
        })
    }

    pub(super) fn update(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
    ) -> Result<bool, Error> {
        let first = !core::mem::replace(&mut self.started, true);
        let changed = events
            .iter()
            .any(|event| event.rd == self.root || event.kind == Kind::Overflow);
        let mut moved = first || changed;
        if moved {
            self.bind(ctx)?;
        }
        let now = if self.bars.iter().any(|b| b.deadline != 0) {
            decode(&ops::bytes(ctx, self.clock)?)?
        } else {
            0
        };
        let refresh = first || changed || !events.is_empty();
        for bar in &mut self.bars {
            moved |= bar.update(ctx, now, refresh)?;
        }
        Ok(moved)
    }

    fn bind(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let roots = ops::children(ctx, self.root)?;
        let (kept, removed): (Vec<_>, Vec<_>) =
            self.bars.drain(..).partition(|bar| roots.contains(&bar.root));
        self.bars = kept;
        for bar in removed {
            bar.close(ctx);
        }
        for root in roots {
            self.bind_one(ctx, root)?;
        }
        Ok(())
    }

    fn bind_one(&mut self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.root == root) {
            bar.rebind(ctx)?;
            return Ok(());
        }
        self.bars.push(Bar::open(ctx, root)?);
        Ok(())
    }

    pub(super) fn top(&self, rows: u16) -> u16 {
        u16::from(rows >= 3 + self.panel(rows) && self.has("bufferline"))
    }

    pub(super) fn attached(&self) -> bool {
        self.has("statusline") || self.has("bufferline")
    }

    fn focused(&self) -> bool {
        self.bars
            .iter()
            .any(|bar| bar.role == "minibuffer" && bar.shown.over != NONE)
    }

    fn picker(&self) -> Option<&Bar> {
        self.bars
            .iter()
            .find(|bar| bar.role == "picker" && bar.shown.over != NONE)
    }

    fn whichkey(&self) -> Option<&Bar> {
        self.bars
            .iter()
            .find(|bar| bar.role == "whichkey" && bar.shown.over != NONE)
    }

    fn panel_bar(&self) -> Option<&Bar> {
        let minibuffer = self
            .bars
            .iter()
            .find(|bar| bar.role == "minibuffer" && bar.shown.over != NONE);
        self.picker().or(minibuffer).or_else(|| self.whichkey())
    }

    fn panel(&self, rows: u16) -> u16 {
        let Some(bar) = self.panel_bar() else { return 0 };
        let wanted =
            u16::try_from(bar.text.lines().count().clamp(1, 9)).unwrap_or(9);
        let minimum = u16::from(bar.role != "whichkey");
        wanted.min(rows.saturating_sub(1).max(minimum))
    }

    fn status(&self, rows: u16) -> bool {
        rows >= 2 + self.panel(rows)
    }

    pub(super) fn height(&self, rows: u16) -> u16 {
        rows.max(1)
            .saturating_sub(self.top(rows))
            .saturating_sub(u16::from(self.status(rows)))
            .saturating_sub(self.panel(rows))
    }

    pub(super) fn has(&self, role: &str) -> bool {
        self.bars.iter().any(|bar| bar.role == role)
    }

    pub(super) fn size(
        &mut self,
        ctx: &dyn Calls,
        cols: u16,
        rows: u16,
    ) -> Result<(), Error> {
        let top = self.top(rows);
        let focused = self.focused();
        let panel = self.panel(rows);
        let status = self.status(rows);
        for bar in &mut self.bars {
            let active = bar.shown.over != NONE;
            let height = match bar.role.as_str() {
                "picker" | "whichkey" if active => panel,
                "bufferline" => u16::from(top > 0),
                "statusline" => u16::from(status),
                "minibuffer" => u16::from(focused && active),
                "notification" => u16::from(status && active),
                _ => 0,
            };
            let size =
                window::Size { cols: u64::from(cols), rows: u64::from(height) };
            bar.size(ctx, size)?;
        }
        Ok(())
    }

    pub(super) fn line(&self, role: &str, cols: u16) -> String {
        let text = self
            .bars
            .iter()
            .find(|bar| bar.role == role)
            .map_or("", |bar| bar.text.as_str());
        shown(text, usize::from(cols))
    }

    pub(super) fn wait_ms(
        &self,
        ctx: &dyn Calls,
        maximum: u64,
    ) -> Result<u64, Error> {
        let Some(until) =
            self.bars.iter().map(|b| b.deadline).filter(|d| *d != 0).min()
        else {
            return Ok(maximum);
        };
        let now: u64 = decode(&ops::bytes(ctx, self.clock)?)?;
        let left = until.saturating_sub(now).div_ceil(1_000_000);
        Ok(maximum.min(left))
    }

    pub(super) fn compose(&self, frame: &mut Frame, cols: u16, rows: u16) {
        if self.status(rows)
            && self
                .bars
                .iter()
                .any(|bar| bar.role == "notification" && bar.shown.over != NONE)
        {
            frame.status = self.line("notification", cols);
        }
        let Some(bar) = self.panel_bar() else { return };
        if self.panel(rows) == 0 {
            return;
        }
        let cursor = (frame.cursor, frame.shape);
        if rows <= 1 {
            frame.lines.clear();
            frame.runs.clear();
        } else {
            let text_rows = usize::from(self.height(rows) + self.top(rows));
            frame.lines.resize(text_rows, String::new());
            frame.runs.resize(text_rows, Vec::new());
        }
        if self.status(rows) {
            let status =
                shown(&core::mem::take(&mut frame.status), usize::from(cols));
            let run = super::display::Run {
                from: 0,
                to: status.len() as u64,
                style: super::look::INVERSE,
            };
            frame.runs.push(
                (!status.is_empty()).then_some(run).into_iter().collect(),
            );
            frame.lines.push(status);
        }
        frame.status.clear();
        bar.compose(frame, cols, self.panel(rows));
        if bar.role == "whichkey" {
            (frame.cursor, frame.shape) = cursor;
        }
    }
}

impl Bar {
    fn rebind(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        self.role = ops::info(ctx, self.root)?.name.ok_or(Error::Invalid)?;
        self.timed = matches!(self.role.as_str(), "notification" | "whichkey")
            && ops::info(ctx, ops::lookup(ctx, self.root, "view")?)?
                .apis
                .contains(&deadline_api(&self.role));
        if !self.timed {
            self.deadline = 0;
        }
        Ok(())
    }

    fn update(
        &mut self,
        ctx: &dyn Calls,
        now: u64,
        refresh: bool,
    ) -> Result<bool, Error> {
        let due = self.deadline != 0 && now >= self.deadline;
        if self.timed && !due && !refresh {
            return Ok(false);
        }
        let expired = due && self.read(ctx)?;
        if !due || refresh {
            return Ok(self.read(ctx)? || expired);
        }
        Ok(expired)
    }

    fn open(ctx: &dyn Calls, root: Rd) -> Result<Self, Error> {
        let view = ctx.open(ops::lookup(ctx, root, "view")?, Rights::READ)?;
        let size = ctx.open(ops::lookup(ctx, root, "size")?, Rights::WRITE)?;
        let role = ops::info(ctx, root)?.name.ok_or(Error::Invalid)?;
        let timed = matches!(role.as_str(), "notification" | "whichkey")
            && ops::info(ctx, ops::lookup(ctx, root, "view")?)?
                .apis
                .contains(&deadline_api(&role));
        Ok(Self {
            timed,
            deadline: 0,
            role,
            root,
            view,
            size,
            told: None,
            shown: window::View {
                over: NONE,
                top: 0,
                cursor: 0,
                shape: BAR,
                spans: Vec::new(),
                status: String::new(),
            },
            source: None,
            text: String::new(),
        })
    }

    fn read(&mut self, ctx: &dyn Calls) -> Result<bool, Error> {
        let view: window::View = decode(&ops::whole(ctx, self.view)?)?;
        if self.timed {
            self.deadline = read_deadline(ctx, self.view, &self.role)?;
        }
        self.source(ctx, view.over)?;
        // Eight escaped label/doc rows and a query fit this read bound.
        let limit = if matches!(self.role.as_str(), "picker" | "whichkey") {
            256 * 1024
        } else {
            CHUNK
        };
        let bytes = self.source.map_or_else(
            || Ok(Vec::new()),
            |(_, h)| ops::read(ctx, h, view.top, limit),
        )?;
        let text = String::from_utf8_lossy(&bytes);
        let text = if matches!(self.role.as_str(), "picker" | "whichkey") {
            text.into_owned()
        } else {
            text.lines().next().unwrap_or("").into()
        };
        let moved = text != self.text || view != self.shown;
        self.text = text;
        self.shown = view;
        Ok(moved)
    }

    fn size(
        &mut self,
        ctx: &dyn Calls,
        size: window::Size,
    ) -> Result<(), Error> {
        if self.told.as_ref() != Some(&size) {
            ops::write(ctx, self.size, 0, encode(&size))?;
            self.told = Some(size);
        }
        Ok(())
    }

    fn source(&mut self, ctx: &dyn Calls, over: Rd) -> Result<(), Error> {
        if self.source.as_ref().map(|(rd, _)| *rd) == Some(over) {
            return Ok(());
        }
        if let Some((_, h)) = self.source.take() {
            ops::shut(ctx, &[h]);
        }
        if over != NONE {
            self.source = Some((over, ctx.open(over, Rights::READ)?));
        }
        Ok(())
    }

    fn compose(&self, frame: &mut Frame, cols: u16, rows: u16) {
        let first = frame.lines.len();
        let mut at = self.shown.top;
        for line in self.text.split('\n').take(usize::from(rows)) {
            frame.lines.push(shown(line, usize::from(cols)));
            frame.runs.push(bar_runs(&self.shown, line, at, usize::from(cols)));
            at += line.len() as u64 + 1;
        }
        let cursor = self.shown.cursor.saturating_sub(self.shown.top);
        let cursor = super::boundary(&self.text, super::at_of(cursor));
        let before = &self.text[..cursor];
        let row = before.bytes().filter(|&c| c == b'\n').count();
        let column = before
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .chars()
            .fold(0, super::next_cell);
        frame.cursor = (
            super::cell(first + row.min(usize::from(rows.saturating_sub(1)))),
            super::cell(column.min(usize::from(cols.saturating_sub(1)))),
        );
        frame.shape = self.shown.shape;
    }

    fn close(self, ctx: &dyn Calls) {
        ops::shut(ctx, &[self.view, self.size]);
        if let Some((_, h)) = self.source {
            ops::shut(ctx, &[h]);
        }
    }
}

fn bar_runs(
    view: &window::View,
    line: &str,
    at: u64,
    cols: usize,
) -> Vec<super::display::Run> {
    let end = at.saturating_add(line.len() as u64);
    view.spans
        .iter()
        .filter_map(|span| {
            let style = super::sgr::look(span.style);
            if span.from >= end || span.to <= at || style == 0 {
                return None;
            }
            let from = super::boundary(
                line,
                super::at_of(span.from.saturating_sub(at)),
            );
            let to =
                super::boundary(line, super::at_of(span.to.saturating_sub(at)));
            let from = shown(&line[..from], cols).len() as u64;
            let to = shown(&line[..to], cols).len() as u64;
            (from < to).then_some(super::display::Run { from, to, style })
        })
        .collect()
}

fn deadline_api(role: &str) -> reovim_kernel_interface::Hash {
    if role == "whichkey" {
        reovim_client_api::chrome::whichkey::hash()
    } else {
        reovim_client_api::chrome::notification::hash()
    }
}

fn read_deadline(
    mut ctx: &dyn Calls,
    view: Handle,
    role: &str,
) -> Result<u64, Error> {
    if role == "whichkey" {
        reovim_client_api::chrome::whichkey::Call(&mut ctx, view).deadline()
    } else {
        reovim_client_api::chrome::notification::Call(&mut ctx, view).deadline()
    }
}
