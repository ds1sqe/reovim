//! Attached chrome Views, with geometry owned by the drawer.

use super::{
    BAR, CHUNK, Calls, Error, Event, Frame, Handle, Kind, NONE, Rd, Rights,
    String, Vec, decode, encode, ops, shown, window,
};

impl super::Tui {
    pub(super) fn status_row(
        &self,
        cols: u16,
        cursor: usize,
        word: &str,
    ) -> String {
        if self.chrome.attached() {
            return self.chrome.line("statusline", cols);
        }
        // shortcut: fallback while neither passive bar is attached.
        self.status(cursor, word)
    }

    /// The status row: the name, where the cursor is, the revision and
    /// whether it is written, then the Plugin's own word.
    fn status(&self, cursor: usize, word: &str) -> String {
        let text = self.text();
        let before = &text[..super::boundary(text, cursor)];
        let line = self.first_line() + before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count();
        let (head, published) = self
            .laid
            .as_ref()
            .map_or((0, 0), |laid| (laid.head, laid.published));
        let mark = if head == published { "" } else { "[+]" };
        let revision = if self.laid.as_ref().is_some_and(|laid| !laid.history) {
            String::from("[readonly]")
        } else {
            alloc::format!("r{head}{mark}")
        };
        alloc::format!(
            "{}  {line}:{}  {revision}   {word}",
            reovim_client_api::one_line(&self.pane.name),
            column + 1
        )
    }
}

impl super::Tui {
    pub(super) fn refresh_ruler(
        &mut self,
        frame: &mut Frame,
        cols: u16,
    ) -> Result<(), Error> {
        if !self.chrome.has("statusline") {
            return Ok(());
        }
        let range = |m: reovim_client_api::windows::pointer_rows::Metrics| {
            (m.stamp.over, m.top, m.visible, m.total)
        };
        let prior = self.pointer_metrics(self.pane.window).map(range);
        let current = self.pane.layout.painted_metrics().map(range);
        if prior != current {
            let host = self.host.clone();
            self.chrome.refresh_status(&host.own())?;
        }
        frame.status = self.chrome.line("statusline", cols);
        Ok(())
    }
}

pub struct Chrome {
    root: Rd,
    manager: Rd,
    context: Rd,
    context_watch: Handle,
    pending: Option<(Rd, Handle, Handle)>,
    pending_text: String,
    clock: Rd,
    bars: Vec<Bar>,
    started: bool,
    tabs: super::tabline::Tabline,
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
    /// Until the first frame is drawn.
    waits: bool,
    deadline: u64,
    floating: Option<reovim_client_api::windows::windows::Float>,
}

impl Chrome {
    pub(super) fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let root = ops::lookup(ctx, dev, "regions")?;
        let _watching = ops::watch(ctx, root)?;
        let context = reovim_sdk::cell::resolve(ctx, dev, "windows/0/context")?;
        let context_watch = ops::watch(ctx, context)?;
        let manager = ops::lookup(ctx, dev, "windows")?;
        let _manager_watch = ops::watch(ctx, manager)?;
        Ok(Self {
            root,
            manager,
            context,
            context_watch,
            pending: None,
            pending_text: String::new(),
            clock: ops::lookup(ctx, dev, "clock")?,
            bars: Vec::new(),
            started: false,
            tabs: super::tabline::Tabline::open(ctx, dev)?,
        })
    }

    pub(super) fn update(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
        drawn: bool,
    ) -> Result<bool, Error> {
        let first = !core::mem::replace(&mut self.started, true);
        let changed = events
            .iter()
            .any(|event| event.rd == self.root || event.kind == Kind::Overflow);
        let mut moved = first || changed;
        if moved {
            self.bind(ctx)?;
        }
        moved |= self.tabs.update(ctx, events, self.has("bufferline"))?;
        moved |= self.pending_input(ctx, events, first)?;
        let now = if self.bars.iter().any(|b| b.deadline != 0) {
            decode(&ops::bytes(ctx, self.clock)?)?
        } else {
            0
        };
        let refresh = first || changed || !events.is_empty();
        for bar in &mut self.bars {
            // What the log says would keep the first text waiting for it.
            let waits = !drawn && bar.role == "notification";
            let waited = core::mem::replace(&mut bar.waits, waits);
            moved |= !waits && bar.update(ctx, now, refresh || waited)?;
        }
        Ok(moved)
    }

    pub(super) fn refresh_open_prompt(
        &mut self,
        ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        let panel = self
            .bars
            .iter_mut()
            .find(|bar| bar.role == "minibuffer" && bar.shown.over != NONE);
        panel.map_or(Ok(false), |bar| bar.read(ctx))
    }

    pub(super) fn refresh_status(
        &mut self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        if let Some(bar) = self.bars.iter_mut().find(|b| b.role == "statusline")
        {
            bar.read(ctx)?;
        }
        Ok(())
    }

    fn pending_input(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
        first: bool,
    ) -> Result<bool, Error> {
        let focus = first || affected(events, self.manager);
        if focus {
            self.focus_context(ctx)?;
        }
        let rebound = focus || affected(events, self.context);
        if rebound {
            let context: reovim_client_api::chrome::regions::Context =
                decode(&ops::bytes(ctx, self.context)?)?;
            self.bind_pending(ctx, context.pending)?;
        }
        if !rebound
            && !self.pending.is_some_and(|(rd, _, _)| affected(events, rd))
        {
            return Ok(false);
        }
        let text = match self.pending {
            Some((_, h, _)) => String::from_utf8(ops::read(ctx, h, 0, CHUNK)?)
                .map_err(|_| Error::Invalid)?,
            None => String::new(),
        };
        let moved = text != self.pending_text;
        self.pending_text = text;
        Ok(moved)
    }

    fn focus_context(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let h = ctx.open(self.manager, Rights::READ)?;
        let result =
            reovim_client_api::windows::windows::Call(&mut &*ctx, h).current();
        ops::close(ctx, h)?;
        let context = ops::lookup(ctx, result?.window, "context")?;
        if context != self.context {
            let watching = ops::watch(ctx, context)?;
            ops::close(ctx, self.context_watch)?;
            self.context = context;
            self.context_watch = watching;
        }
        Ok(())
    }

    fn bind_pending(&mut self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.pending.is_some_and(|(before, _, _)| before == rd) {
            return Ok(());
        }
        if let Some((_, h, watching)) = self.pending.take() {
            ops::shut(ctx, &[h, watching]);
        }
        if rd == NONE {
            return Ok(());
        }
        let h = ctx.open(rd, Rights::READ)?;
        let watching = ops::watch(ctx, rd).inspect_err(|_| {
            let _ = ops::close(ctx, h);
        })?;
        self.pending = Some((rd, h, watching));
        Ok(())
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
        self.top_with_panel(rows, self.panel(rows))
    }

    fn top_with_panel(&self, rows: u16, panel: u16) -> u16 {
        let visible = self
            .bars
            .iter()
            .find(|bar| bar.role == "bufferline")
            .map_or_else(|| self.tabs.visible(), |bar| bar.shown.over != NONE);
        u16::from(
            rows >= 3 + panel.max(self.popup_rows(rows))
                && self.tabs.enabled()
                && visible,
        )
    }

    fn popup_rows(&self, rows: u16) -> u16 {
        self.bars
            .iter()
            .filter(|bar| bar.role == "picker" && bar.shown.over != NONE)
            .map(|bar| {
                u16::try_from(bar.text.lines().count().clamp(1, 9))
                    .unwrap_or(9)
                    .min(rows.saturating_sub(1))
            })
            .max()
            .unwrap_or(0)
    }

    pub(super) fn top_line(
        &self,
        cols: u16,
        theme: &super::sgr::Theme,
    ) -> super::display::Line {
        if self.has("bufferline") {
            self.drawn("bufferline", cols, theme)
        } else {
            self.tabs.drawn(cols, theme)
        }
    }

    pub(super) fn float_base(
        &self,
        window: Rd,
        theme: &super::sgr::Theme,
    ) -> u64 {
        self.bars
            .iter()
            .find(|bar| {
                bar.floating
                    .as_ref()
                    .is_some_and(|request| request.window == window)
            })
            .map_or_else(
                || super::theme::normal(theme),
                |bar| super::theme::region(theme, &bar.role),
            )
    }

    pub(super) fn is_float(&self, window: Rd) -> bool {
        self.bars.iter().any(|bar| {
            bar.floating
                .as_ref()
                .is_some_and(|request| request.window == window)
        })
    }

    pub(super) fn keyboard_float(&self) -> Option<Rd> {
        self.bars
            .iter()
            .find(|bar| bar.role == "picker" && bar.shown.over != NONE)
            .and_then(|bar| bar.floating.as_ref().map(|request| request.window))
    }

    pub(super) fn attached(&self) -> bool {
        self.has("statusline") || self.has("bufferline")
    }

    pub(super) fn focused(&self) -> bool {
        self.bars
            .iter()
            .any(|bar| bar.role == "minibuffer" && bar.shown.over != NONE)
    }

    fn panel_bar(&self) -> Option<&Bar> {
        self.bars
            .iter()
            .find(|bar| bar.role == "minibuffer" && bar.shown.over != NONE)
    }

    fn panel(&self, rows: u16) -> u16 {
        let Some(bar) = self.panel_bar() else { return 0 };
        let wanted =
            u16::try_from(bar.text.lines().count().clamp(1, 9)).unwrap_or(9);
        let minimum = u16::from(bar.role != "whichkey");
        wanted.min(rows.saturating_sub(1).max(minimum))
    }

    fn noticed(&self) -> bool {
        self.bars
            .iter()
            .any(|bar| bar.role == "notification" && bar.shown.over != NONE)
    }

    fn status(&self, rows: u16) -> bool {
        rows >= 2 + self.panel(rows)
    }

    pub(super) fn height(&self, rows: u16) -> u16 {
        self.height_with_panel(rows, self.panel(rows))
    }

    // A command can move focus before the minibuffer has been dismissed.
    // Its temporary rows must not determine persistent split weights.
    pub(super) fn heights(&self, rows: u16) -> (u16, u16) {
        let panel = self.panel(rows);
        let height = self.height_with_panel(rows, panel);
        let settled =
            if panel == 0 { height } else { self.height_with_panel(rows, 0) };
        (height, settled)
    }

    fn height_with_panel(&self, rows: u16, panel: u16) -> u16 {
        rows.max(1)
            .saturating_sub(self.top_with_panel(rows, panel))
            .saturating_sub(u16::from(rows >= 2 + panel))
            .saturating_sub(panel)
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
        let status = self.status(rows);
        // A picker leaves the row of what is said to be read.
        let said = status && self.noticed();
        let main = rows.saturating_sub(top).saturating_sub(u16::from(said));
        let available = self.height(rows);
        for bar in &mut self.bars {
            let bounds = bar.bounds(ctx, cols, main, available, rows)?;
            bar.place(ctx, self.manager, cols, bounds)?;
            let active = bar.shown.over != NONE;
            let floating_rows =
                u16::try_from(bar.text.lines().count().clamp(1, 9))
                    .unwrap_or(9)
                    .min(main.saturating_sub(1).max(1));
            let height = match bar.role.as_str() {
                "picker" => floating_rows,
                "whichkey" => continue,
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

    pub(super) fn now(&self, ctx: &dyn Calls) -> Result<u64, Error> {
        decode(&ops::bytes(ctx, self.clock)?)
    }

    pub(super) fn drawn(
        &self,
        role: &str,
        cols: u16,
        theme: &super::sgr::Theme,
    ) -> super::display::Line {
        let line = self.line(role, cols);
        self.bars.iter().find(|bar| bar.role == role).map_or_else(
            || {
                painted_line(
                    &line,
                    &[],
                    super::theme::region(theme, role),
                    cols,
                )
            },
            |bar| bar.drawn_line(&line, bar.shown.top, cols, theme),
        )
    }

    pub(super) fn status_line(
        &self,
        text: &str,
        cols: u16,
        theme: &super::sgr::Theme,
    ) -> super::display::Line {
        let role = if self.noticed() { "notification" } else { "statusline" };
        let runs = self
            .bars
            .iter()
            .find(|bar| bar.role == role)
            .map_or_else(Vec::new, |bar| {
                bar_runs(&bar.shown, text, bar.shown.top, cols, theme)
            });
        painted_line(text, &runs, super::theme::region(theme, role), cols)
    }

    pub(super) fn compose(
        &self,
        frame: &mut Frame,
        cols: u16,
        rows: u16,
        theme: &super::sgr::Theme,
    ) {
        if self.status(rows) && self.noticed() {
            frame.status = notification_line(
                &self.line("notification", cols),
                &self.pending_text,
                usize::from(cols),
            );
        }
        let text_rows = usize::from(self.height(rows) + self.top(rows));
        let blank = painted_line("", &[], super::theme::normal(theme), cols);
        frame.lines.resize(text_rows, blank.text);
        frame.runs.resize(text_rows, blank.runs);
        if self.status(rows) {
            let line = self.status_line(&frame.status, cols, theme);
            frame.lines.push(line.text);
            frame.runs.push(line.runs);
        }
        let Some(bar) = self.panel_bar().filter(|_| self.panel(rows) > 0)
        else {
            return;
        };
        let cursor = (frame.cursor, frame.shape);
        frame.status.clear();
        bar.compose(frame, cols, self.panel(rows), theme);
        if bar.role == "whichkey" {
            (frame.cursor, frame.shape) = cursor;
        }
    }
}

impl Bar {
    fn bounds(
        &mut self,
        ctx: &dyn Calls,
        cols: u16,
        main: u16,
        rows: u16,
        screen: u16,
    ) -> Result<u16, Error> {
        if self.role != "whichkey" {
            return Ok(main);
        }
        let size = window::Size {
            cols: u64::from(cols),
            rows: u64::from(rows.saturating_sub(1).min(screen / 3)),
        };
        if self.told.as_ref() != Some(&size) {
            self.size(ctx, size)?;
            self.read(ctx)?;
        }
        Ok(rows)
    }

    fn place(
        &mut self,
        mut ctx: &dyn Calls,
        manager: Rd,
        cols: u16,
        rows: u16,
    ) -> Result<(), Error> {
        if !matches!(self.role.as_str(), "picker" | "whichkey")
            || self.shown.over == NONE
        {
            return Ok(());
        }
        let window: Rd =
            decode(&ops::bytes(ctx, ops::lookup(ctx, self.root, "window")?)?)?;
        let limit = if self.role == "picker" { 9 } else { usize::MAX };
        let request = reovim_client_api::windows::windows::Float {
            window,
            anchor: NONE,
            at: 0,
            corner: 2,
            row: i64::from(rows),
            col: 0,
            width: u64::from(cols.max(1)),
            height: u64::try_from(self.text.lines().count().clamp(1, limit))
                .unwrap_or(u64::MAX)
                .min(u64::from(rows.saturating_sub(1).max(1))),
            z: if self.role == "picker" { 1000 } else { 500 },
            focusable: false,
            mouse: self.role == "picker",
        };
        if self.floating.as_ref() == Some(&request) {
            return Ok(());
        }
        let h = ctx.open(manager, Rights::WRITE)?;
        let result = reovim_client_api::windows::windows::Call(&mut ctx, h)
            .floating(request.clone());
        ops::close(ctx, h)?;
        result?;
        self.floating = Some(request);
        Ok(())
    }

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
            waits: false,
            floating: None,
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

    fn compose(
        &self,
        frame: &mut Frame,
        cols: u16,
        rows: u16,
        theme: &super::sgr::Theme,
    ) {
        let first = frame.lines.len();
        let mut at = self.shown.top;
        for line in self.text.split('\n').take(usize::from(rows)) {
            let next = at + line.len() as u64 + 1;
            let line = self.drawn_line(line, at, cols, theme);
            frame.lines.push(line.text);
            frame.runs.push(line.runs);
            at = next;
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
            .fold(0, |cell, c| super::next_cell(cell, c, 8));
        frame.cursor = (
            super::cell(first + row.min(usize::from(rows.saturating_sub(1)))),
            super::cell(column.min(usize::from(cols.saturating_sub(1)))),
        );
        frame.shape = self.shown.shape;
    }

    fn drawn_line(
        &self,
        line: &str,
        at: u64,
        cols: u16,
        theme: &super::sgr::Theme,
    ) -> super::display::Line {
        let runs = bar_runs(&self.shown, line, at, cols, theme);
        painted_line(line, &runs, super::theme::region(theme, &self.role), cols)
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
    cols: u16,
    theme: &super::sgr::Theme,
) -> Vec<super::display::Run> {
    let width = usize::from(cols);
    view.spans
        .iter()
        .filter_map(|span| {
            let style = theme.look(span.style);
            let end = at.saturating_add(line.len() as u64);
            if span.from >= end || span.to <= at || style == 0 {
                return None;
            }
            let from = super::boundary(
                line,
                super::at_of(span.from.saturating_sub(at)),
            );
            let to =
                super::boundary(line, super::at_of(span.to.saturating_sub(at)));
            let from = shown(&line[..from], width).len() as u64;
            let to = shown(&line[..to], width).len() as u64;
            (from < to).then_some(super::display::Run { from, to, style })
        })
        .collect()
}

pub fn painted_line(
    text: &str,
    runs: &[super::display::Run],
    base: u64,
    cols: u16,
) -> super::display::Line {
    let mut text = shown(text, usize::from(cols));
    let width = text.chars().fold(0, |cell, c| super::next_cell(cell, c, 8));
    if super::theme::colored_background(base) {
        text.push_str(&" ".repeat(usize::from(cols).saturating_sub(width)));
    }
    let mut styles = Vec::new();
    for (byte, c) in text.char_indices() {
        let mut style = base;
        for run in runs
            .iter()
            .filter(|r| r.from <= byte as u64 && (byte as u64) < r.to)
        {
            style = super::look::over(style, run.style);
        }
        styles.extend(core::iter::repeat_n(style, super::width(c)));
    }
    styles.push(0);
    let runs = super::coalesced(&text, &styles);
    super::display::Line { text, runs }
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

fn affected(events: &[Event], rd: Rd) -> bool {
    events.iter().any(|event| event.rd == rd || event.kind == Kind::Overflow)
}

/// `notice`, cut for the first line of `pending`, which says what the
/// editor waits for. The second line stands beside a whole notice only.
fn notification_line(notice: &str, pending: &str, width: usize) -> String {
    let cells = |text: &str| {
        text.chars().fold(0, |cell, c| super::next_cell(cell, c, 8))
    };
    let (first, second) = pending.split_once('\n').unwrap_or((pending, ""));
    let both = [first, second.trim_end_matches('\n')];
    let both = both.into_iter().filter(|line| !line.is_empty());
    let both = both.collect::<Vec<_>>().join("; ");
    let fits = cells(notice) + 1 + cells(&both) <= width;
    let pending = if fits { both.as_str() } else { first };
    if pending.is_empty() {
        return String::from(notice);
    }
    let pending = shown(pending, width);
    let wanted = cells(&pending);
    let mut line = shown(notice, width.saturating_sub(wanted + 1));
    let used = cells(&line);
    line.extend(core::iter::repeat_n(' ', width.saturating_sub(used + wanted)));
    line.push_str(&pending);
    line
}

#[cfg(test)]
mod notification_tests {
    use super::notification_line;
    #[test]
    fn pending_input_clips_notice_by_cells_and_keeps_narrow_rows_valid() {
        assert_eq!(notification_line("writing", "22", 12), "writing   22");
        assert_eq!(notification_line("漢字", "22", 6), "漢  22");
        assert_eq!(notification_line("writing", "22", 1), "2");
        assert_eq!(notification_line("writing", "", 12), "writing");
    }

    #[test]
    fn a_notice_goes_whole_before_the_second_line_of_what_is_pending() {
        for (pending, width, row) in [
            ("\nfile", 11, "reason file"),
            ("\nfile", 10, "reason"),
            ("2d\nfile", 15, "reason 2d; file"),
            ("2d\nfile", 14, "reason      2d"),
            ("2d\nfile", 8, "reaso 2d"),
        ] {
            assert_eq!(notification_line("reason", pending, width), row);
        }
    }
}
