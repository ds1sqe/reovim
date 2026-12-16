//! Per-window subscriptions and focus selection.

use crate::{
    BTreeSet, Error, FIRST, Host, NONE, Pane, PaneCells, Rd, Rights, String,
    Tui, UNNAMED, Vec, cell, layout, open, ops,
};
use reovim_client_api::windows::windows;
use reovim_kernel_interface::Calls;

impl Pane {
    fn invalidate(
        &mut self,
        events: &[reovim_kernel_interface::Event],
        dirty: &BTreeSet<Rd>,
        global: bool,
    ) -> bool {
        if let Some(snapshot) = self.presentation.get_mut() {
            snapshot.invalidate_runs(events);
        }
        if self.panel.is_some()
            && (global || crate::retained::pane_changed(self, events, dirty))
        {
            self.panel = None;
            return true;
        }
        false
    }

    pub(super) fn open(
        host: &Host,
        window: Rd,
        layouts: &layout::Layouts,
        editing: bool,
    ) -> Result<Self, Error> {
        let ctx = host.own();
        let layout = layouts.window(host, window)?;
        layout.editing.set(editing);
        let cells = PaneCells::open(&ctx, window)?;
        let options = match crate::view_options::Options::open(&ctx, window) {
            Ok(options) => options,
            Err(error) => {
                ops::shut(
                    &ctx,
                    &[cells.view, cells.ask, cells.size, cells.watch],
                );
                return Err(error);
            }
        };
        Ok(Self {
            window,
            cells,
            layout,
            options,
            shown: None,
            bytes: Vec::new(),
            ask: open::Ask {
                target: NONE,
                plugin: String::new(),
                name: String::new(),
                line: 0,
                locator: String::new(),
            },
            name: String::from(UNNAMED),
            named: None,
            size: (FIRST.0, FIRST.1 - 1),
            panel: None,
            view_failed: false,
            last_tile: None,
            last_float: None,
            presentation: core::cell::RefCell::new(None),
        })
    }

    fn close(
        self,
        host: &Host,
        layouts: &layout::Layouts,
    ) -> Result<(), Error> {
        let ctx = host.own();
        ops::shut(
            &ctx,
            &[
                self.cells.view,
                self.cells.ask,
                self.cells.size,
                self.cells.watch,
            ],
        );
        self.options.close(&ctx);
        layouts.forget(host, self.window)
    }
}

impl PaneCells {
    fn open(ctx: &dyn Calls, window: Rd) -> Result<Self, Error> {
        let view = cell::resolve(ctx, window, "view")?;
        let ask = cell::resolve(ctx, window, "ask")?;
        let size = cell::resolve(ctx, window, "size")?;
        let view = ctx.open(view, Rights::READ)?;
        let mut held = Vec::new();
        held.push(view);
        let opened = (|| {
            let watch = ops::watch(ctx, window)?;
            held.push(watch);
            let ask = ctx.open(ask, Rights::READ)?;
            held.push(ask);
            let size = ctx.open(size, Rights::WRITE)?;
            Ok(Self { watch, size, ask, view })
        })();
        if opened.is_err() {
            ops::shut(ctx, &held);
        }
        opened
    }
}

impl Tui {
    pub(super) fn select(&mut self, window: Rd) -> Result<(), Error> {
        let editing = !self.chrome.is_float(window);
        if self.pane.window == window {
            self.pane.layout.editing.set(editing);
            return Ok(());
        }
        let pane = match self.panes.remove(&window) {
            Some(pane) => pane,
            None => Pane::open(&self.host, window, &self.layouts, editing)?,
        };
        pane.layout.editing.set(editing);
        let old = core::mem::replace(&mut self.pane, pane);
        self.panes.insert(old.window, old);
        Ok(())
    }

    pub(super) fn focused_view(&mut self) -> Result<(), Error> {
        while !self.focused_pass()? {
            self.resize_after_prompt()?;
        }
        Ok(())
    }

    fn resize_after_prompt(&mut self) -> Result<(), Error> {
        // The command may have closed the prompt and opened a window in
        // the same read. Size the new view before its first read.
        let host = self.host.clone();
        if self.chrome.refresh_open_prompt(&host.own())? {
            self.moved = true;
            let (cols, rows) = self.size;
            let (height, settled) = self.chrome.heights(rows);
            self.main_rows = height;
            self.geometry.size(cols, height, rows, settled);
            self.chrome.size(&host.own(), cols, rows)?;
        }
        Ok(())
    }

    fn focused_pass(&mut self) -> Result<bool, Error> {
        let before = self.geometry.focused(&self.ctx())?;
        let press = self.pointing.focus_press.take() == Some(before.window);
        if self.pane.window != before.window {
            self.cancel_zoom();
            self.moved = true;
        }
        // Let the Plugin resolve a focus press against the painted size.
        // If growth changes it, read the view again at its new size.
        if !press {
            self.size_panes()?;
        }
        self.select(before.window)?;
        self.pane.panel = None;
        let result = self.viewed();
        let after = self.geometry.focused(&self.ctx())?;
        let same = before.window == after.window;
        let resize = press || before.revision != after.revision;
        if same && (!resize || !self.size_panes()?) {
            self.pane.view_failed = result.is_err();
            self.outcome("frame window", before.window, result);
            return Ok(true);
        }
        changed_view(&self.ctx(), before.window, result)?;
        Ok(false)
    }

    pub(super) fn retire_panes(&mut self) -> Result<(), Error> {
        let live: BTreeSet<_> =
            self.geometry.windows(&self.ctx())?.into_iter().collect();
        let retired: Vec<_> = self
            .panes
            .keys()
            .copied()
            .filter(|window| !live.contains(window))
            .collect();
        for window in retired {
            let pane = self.panes.remove(&window).ok_or(Error::Gone)?;
            self.forget_failures(window);
            pane.close(&self.host, &self.layouts)?;
        }
        Ok(())
    }
}

fn changed_view(
    ctx: &dyn Calls,
    window: Rd,
    result: Result<(), Error>,
) -> Result<(), Error> {
    match result {
        Ok(()) => Ok(()),
        // Local info reports Invalid once the Resource has retired.
        Err(Error::Gone | Error::Closed) => match ops::info(ctx, window) {
            Err(Error::Gone | Error::Closed | Error::Invalid) => Ok(()),
            _ => result,
        },
        _ => result,
    }
}

impl Tui {
    pub(super) fn rectangles(
        &self,
    ) -> Result<Vec<reovim_client_api::windows::geometry::Rect>, Error> {
        self.tiled().map(|(areas, _)| areas)
    }

    pub(super) fn tiled(
        &self,
    ) -> Result<
        (
            Vec<reovim_client_api::windows::geometry::Rect>,
            Vec<crate::geometry::Edge>,
        ),
        Error,
    > {
        let tree = self.geometry.current(&self.ctx())?;
        match self.geometry.allocation(&self.ctx(), &tree) {
            Err(Error::Busy) => Ok((
                alloc::vec![reovim_client_api::windows::geometry::Rect {
                    window: self.geometry.focused(&self.ctx())?.window,
                    row: 0,
                    col: 0,
                    rows: tree.size.rows,
                    cols: tree.size.cols,
                },],
                Vec::new(),
            )),
            result => result,
        }
    }

    pub(super) fn float_areas(
        &self,
    ) -> Result<Vec<reovim_client_api::windows::geometry::Rect>, Error> {
        self.geometry.floating_rectangles(
            &self.ctx(),
            self.chrome.top(self.size.1),
            crate::window::Size {
                cols: u64::from(self.size.0.max(1)),
                rows: u64::from(self.size.1.max(1)),
            },
            self.rectangles()?,
        )
    }

    fn visible_areas(
        &self,
    ) -> Result<Vec<reovim_client_api::windows::geometry::Rect>, Error> {
        let mut areas = self.rectangles()?;
        areas.extend(self.float_areas()?);
        Ok(areas)
    }

    pub(super) fn close_unfocused_sides(&mut self) -> Result<(), Error> {
        let host = self.host.clone();
        let ctx = host.own();
        let mut calls: &dyn Calls = &ctx;
        let mut windows = windows::Call(&mut calls, self.cells.windows);
        for side in self.geometry.unfocused_sides(&ctx)? {
            let closed = windows.close(side);
            self.outcome("close side window", side, closed);
        }
        Ok(())
    }

    pub(super) fn focus_modal(
        &self,
        current: &windows::Current,
    ) -> Result<bool, Error> {
        let ctx = self.ctx();
        let modal = self.geometry.modal_window(&ctx, current.revision)?;
        if modal == NONE || modal == current.window {
            return Ok(false);
        }
        let context = ops::lookup(&ctx, current.window, "context")?;
        let facts: reovim_client_api::chrome::regions::Context =
            crate::decode(&ops::bytes(&ctx, context)?)?;
        if facts.pending != NONE && !ops::bytes(&ctx, facts.pending)?.is_empty()
            || facts.recording != NONE
                && !ops::bytes(&ctx, facts.recording)?.trim_ascii().is_empty()
            || binding_held(&ctx, facts.keymap)?
            || facts.mode != NONE
                && !matches!(
                    ops::bytes(&ctx, facts.mode)?.trim_ascii_end(),
                    b"" | b"normal"
                )
        {
            return Ok(false);
        }
        let mut calls: &dyn Calls = &ctx;
        let result = windows::Call(&mut calls, self.cells.windows)
            .focus(windows::Focus { window: modal, direction: String::new() });
        match result {
            Ok(window) => Ok(window != current.window),
            Err(Error::Busy | Error::Denied) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn size_panes(&mut self) -> Result<bool, Error> {
        let focused = self.geometry.focused(&self.ctx())?.window;
        let mut changed = false;
        for area in self.visible_areas()? {
            self.select(area.window)?;
            changed |= self.size_pane(area.cols, area.rows)?;
        }
        self.select(focused)?;
        Ok(changed)
    }

    fn size_pane(&mut self, cols: u64, rows: u64) -> Result<bool, Error> {
        let size = (
            u16::try_from(cols).map_err(|_| Error::Invalid)?,
            u16::try_from(rows).map_err(|_| Error::Invalid)?,
        );
        if self.pane.size == size {
            return Ok(false);
        }
        let value = crate::window::Size { cols, rows };
        ops::write(
            &self.ctx(),
            self.pane.cells.size,
            0,
            crate::encode(&value),
        )?;
        self.pane.panel = None;
        self.pane.size = size;
        self.moved = true;
        Ok(true)
    }

    pub(super) fn passive_views(&mut self) -> Result<(), Error> {
        let focused = self.geometry.focused(&self.ctx())?.window;
        let areas = self
            .visible_areas()?
            .into_iter()
            .filter(|area| area.window != focused);
        for area in areas {
            self.select(area.window)?;
            let view = self.passive_view();
            self.pane.view_failed = view.is_err();
            self.outcome("frame window", area.window, view);
        }
        self.select(focused)?;
        Ok(())
    }

    fn passive_view(&mut self) -> Result<(), Error> {
        if self.pane.panel.is_none() {
            self.viewed()?;
            self.settled()?;
        }
        Ok(())
    }

    pub(super) fn update_options(
        &mut self,
        events: &[reovim_kernel_interface::Event],
    ) -> Result<(), Error> {
        let host = self.host.clone();
        self.moved |= events.iter().any(|event| {
            event.rd == self.pane.window || self.panes.contains_key(&event.rd)
        });
        for pane in self.panes.values_mut() {
            self.moved |= pane.options.update(&host.own(), events)?;
        }
        Ok(())
    }

    pub(super) fn mark_cached(
        &mut self,
        events: &[reovim_kernel_interface::Event],
    ) {
        self.changes.borrow_mut().retire(&self.ctx(), events);
        let changed = |(&rd, laid): (&Rd, &crate::Laid)| {
            cache_changed(laid, events).then_some(rd)
        };
        self.dirty.extend(self.cached.iter().filter_map(changed));
        if let Some(laid) =
            self.laid.as_ref().filter(|laid| cache_changed(laid, events))
        {
            self.dirty.insert(laid.rd);
        }
        let global =
            events.iter().any(|e| e.rd == self.theme.rd || e.rd == crate::SELF);
        for pane in
            self.panes.values_mut().chain(core::iter::once(&mut self.pane))
        {
            self.moved |= pane.invalidate(events, &self.dirty, global);
        }
    }

    pub(super) fn refresh_dirty(&mut self, rd: Rd) -> Result<(), Error> {
        if self.dirty.remove(&rd) {
            self.read_text()?;
            self.refresh_looks(rd)?;
        }
        if let Some(laid) = &self.laid {
            self.pane.layout.edits.borrow_mut().show(
                laid.rd,
                laid.generation,
                &mut self.changes.borrow_mut(),
            );
        }
        Ok(())
    }

    pub(super) fn prune_text(&mut self) -> Result<(), Error> {
        let shown = self
            .panes
            .values()
            .chain(core::iter::once(&self.pane))
            .filter_map(|pane| pane.shown.as_ref().map(|view| view.over))
            .collect::<BTreeSet<_>>();
        let unused = self
            .cached
            .keys()
            .copied()
            .filter(|rd| !shown.contains(rd))
            .collect::<Vec<_>>();
        for rd in unused {
            let laid = self.cached.remove(&rd).ok_or(Error::Gone)?;
            self.dirty.remove(&rd);
            self.forget_failures(rd);
            crate::unlay(&self.ctx(), &laid)?;
        }
        Ok(())
    }

    pub(super) fn park_text(&mut self, laid: crate::Laid) -> Result<(), Error> {
        let used = self.panes.values().any(|pane| {
            pane.shown.as_ref().is_some_and(|view| view.over == laid.rd)
        });
        if used {
            self.cached.insert(laid.rd, laid);
            return Ok(());
        }
        self.forget_failures(laid.rd);
        crate::unlay(&self.ctx(), &laid)
    }
}

fn cache_changed(
    laid: &crate::Laid,
    events: &[reovim_kernel_interface::Event],
) -> bool {
    use reovim_kernel_interface::Kind;
    events.iter().any(|event| {
        event.kind == Kind::Overflow
            || event.rd == laid.rd
            || laid.source.is_some_and(|(rd, _)| rd == event.rd)
            || event.rd == crate::SELF
            || laid.looks.iter().any(|(rd, _)| *rd == event.rd)
    })
}

fn binding_held(mut ctx: &dyn Calls, keymap: Rd) -> Result<bool, Error> {
    use reovim_client_api::chrome::keymap;

    if keymap == NONE {
        return Ok(false);
    }
    let h = ctx.open(keymap, Rights::READ)?;
    let hints = keymap::Call(&mut ctx, h).current();
    ops::close(ctx, h)?;
    Ok(hints?.since != 0)
}
