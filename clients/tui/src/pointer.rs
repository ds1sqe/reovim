//! Native pointer routing uses the last composed screen geometry.

use crate::{Error, Tui, Vec, ops, scrollbar};
use reovim_client_api::NONE;
use reovim_client_api::windows::{
    geometry::Rect, pointer as wire, pointer_rows, windows,
};
use reovim_kernel_interface::{Calls, Rd};

#[derive(Default)]
pub struct Pointer {
    pub(super) focus_press: Option<Rd>,
    areas: Vec<Area>,
    capture: Option<Capture>,
    edges: Vec<crate::geometry::Edge>,
    edge: Option<(crate::geometry::Edge, i64)>,
}

#[derive(Clone)]
pub struct Area {
    rect: Rect,
    metrics: pointer_rows::Metrics,
    anchor: Rd,
    top: u64,
    border: u64,
    focusable: bool,
    mouse: bool,
    scrollbar: bool,
}

#[derive(Clone)]
struct Capture {
    area: Area,
    seek: Option<(i64, u64)>,
}

impl Area {
    fn contains(&self, row: i64, col: i64) -> bool {
        let (Ok(row), Ok(col)) = (u64::try_from(row), u64::try_from(col))
        else {
            return false;
        };
        let start = self.top;
        let left = self.rect.col.saturating_sub(self.border);
        row >= start
            && row
                < self
                    .rect
                    .row
                    .saturating_add(self.rect.rows)
                    .saturating_add(self.border)
            && col >= left
            && col
                < self
                    .rect
                    .col
                    .saturating_add(self.rect.cols)
                    .saturating_add(self.border)
    }

    fn track(&self, row: i64, col: i64) -> bool {
        self.scrollbar
            && self.rect.cols > 1
            && col == i64::try_from(self.rect.cols - 1).unwrap_or(i64::MAX)
            && row >= 0
            && u64::try_from(row).unwrap_or(u64::MAX) < self.rect.rows
            && self.metrics.total > self.metrics.visible
    }
}

impl Tui {
    /// Admit a raw pointer packet using the last composed screen.
    ///
    /// Row/col are terminal cells; Client/window stamps supplied by the
    /// adapter are replaced. Wheel deltas are signed cell distances.
    /// `tick` runs the consumer after a bounded batch of ordered packets.
    ///
    /// ```no_run
    /// # fn point(tui: &mut reovim_client_tui::Tui,
    /// # event: reovim_client_api::windows::pointer::Event)
    /// # -> Result<(), reovim_kernel_interface::Error> {
    /// tui.pointer(event)?;
    /// tui.tick()?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    /// Invalid raw packets, or an unexpected Client service failure.
    pub fn pointer(&mut self, mut event: wire::Event) -> Result<(), Error> {
        raw(&event)?;
        if event.action == 1 {
            self.kinetic.clear();
        }
        let current = self.geometry.focused(&self.ctx())?;
        let modal =
            self.geometry.modal_window(&self.ctx(), current.revision)?;
        if modal != NONE {
            self.confine_capture(modal);
        }
        if modal == NONE && self.pointer_edge(&event)? {
            return Ok(());
        }
        let captured = self.pointing.capture.clone();
        let area = self.pointer_target(&event, captured.as_ref(), modal);
        if modal != NONE && area.is_none() {
            return Ok(());
        }
        let result = self.pointer_event(&mut event, area, captured.as_ref());
        if matches!(result, Err(Error::Gone | Error::Closed)) {
            self.pointing.capture = None;
        } else if !matches!(result, Ok(()) | Err(Error::Stale | Error::Busy)) {
            result?;
        }
        Ok(())
    }

    fn confine_capture(&mut self, modal: Rd) {
        self.pointing.edge = None;
        let Some(held) = self.pointing.capture.as_ref() else { return };
        let visible = self.pointing.areas.iter().any(|area| {
            area.rect.window == held.area.rect.window
                && (area.rect.window == modal || area.anchor == modal)
        });
        if !visible {
            self.pointing.capture = None;
        }
    }

    pub(super) fn pointer_panel(&self, rect: Rect, areas: &mut Vec<Area>) {
        self.pointer_area(rect, 0, (true, true), NONE, areas);
    }

    fn pointer_target(
        &self,
        event: &wire::Event,
        captured: Option<&Capture>,
        modal: Rd,
    ) -> Option<Area> {
        if let Some(captured) =
            captured.filter(|_| matches!(event.action, 0 | 2))
        {
            let current = self
                .pointing
                .areas
                .iter()
                .find(|area| area.rect.window == captured.area.rect.window);
            return Some(current.unwrap_or(&captured.area).clone());
        }
        self.pointing
            .areas
            .iter()
            .rev()
            .filter(|area| {
                modal == NONE
                    || area.rect.window == modal
                    || area.anchor == modal
            })
            .find(|area| area.mouse && area.contains(event.row, event.col))
            .cloned()
    }

    fn pointer_event(
        &mut self,
        event: &mut wire::Event,
        area: Option<Area>,
        captured: Option<&Capture>,
    ) -> Result<(), Error> {
        event.window = NONE;
        event.mapping = 0;
        let Some(area) = area else { return self.pointer_post(event) };
        let host = self.host.clone();
        let ctx = host.own();
        let mut calls: &dyn Calls = &ctx;
        let mut manager = windows::Call(&mut calls, self.cells.windows);
        manager.inspect(area.rect.window)?;
        if event.action == 1 && event.button == 1 && area.focusable {
            manager.focus(windows::Focus {
                window: area.rect.window,
                direction: alloc::string::String::new(),
            })?;
            self.pointing.focus_press = Some(area.rect.window);
        }
        event.window = area.rect.window;
        event.mapping = area.metrics.stamp.mapping;
        event.row = local(event.row, area.rect.row);
        event.col = local(event.col, area.rect.col);
        if event.action == 1 && event.button == 1 {
            self.pointer_press(event, &area);
        } else if event.action == 0 && event.button == 1 {
            seek_drag(event, &area, captured);
        } else if event.action == 2 && matches!(event.button, 0 | 1) {
            self.pointing.capture = None;
        }
        self.pointer_post(event)
    }

    fn pointer_press(&mut self, event: &mut wire::Event, area: &Area) {
        let seek = if area.track(event.row, event.col) {
            let top = track_top(area, event.row);
            let origin = event.row;
            seek_event(event, top);
            Some((origin, top))
        } else {
            None
        };
        self.pointing.capture = Some(Capture { area: area.clone(), seek });
    }

    pub(super) fn pointer_post(
        &mut self,
        event: &wire::Event,
    ) -> Result<(), Error> {
        ops::write(
            &self.ctx(),
            self.cells.pointer,
            0,
            reovim_sdk::encode(event),
        )?;
        self.kinetic_event(event)
    }

    pub(super) fn pointer_metrics(
        &self,
        window: reovim_kernel_interface::Rd,
    ) -> Option<pointer_rows::Metrics> {
        self.pointing
            .areas
            .iter()
            .find(|area| area.rect.window == window)
            .map(|area| area.metrics.clone())
    }

    pub(super) fn pointer_tile(&self, mut rect: Rect, areas: &mut Vec<Area>) {
        rect.row += u64::from(self.chrome.top(self.size.1));
        self.pointer_area(rect, 0, (true, true), NONE, areas);
    }

    pub(super) fn pointer_float(
        &self,
        rect: Rect,
        border: u64,
        areas: &mut Vec<Area>,
    ) -> Result<Rd, Error> {
        let ctx = self.ctx();
        let mut calls: &dyn Calls = &ctx;
        let request = windows::Call(&mut calls, self.cells.windows)
            .placement(rect.window)?
            .request;
        self.pointer_area(
            rect,
            border,
            (request.focusable, request.mouse),
            request.anchor,
            areas,
        );
        Ok(request.anchor)
    }

    pub(super) fn pointer_areas(
        &mut self,
        areas: Vec<Area>,
        mut edges: Vec<crate::geometry::Edge>,
    ) {
        let top = u64::from(self.chrome.top(self.size.1));
        for edge in &mut edges {
            edge.rect.row += top;
        }
        if self.pointing.edge.as_ref().is_some_and(|(held, _)| {
            !edges
                .iter()
                .any(|edge| edge.node == held.node && edge.total == held.total)
        }) {
            self.pointing.edge = None;
        }
        self.pointing.areas = areas;
        self.pointing.edges = edges;
    }

    fn pointer_edge(&mut self, event: &wire::Event) -> Result<bool, Error> {
        if let Some((edge, origin)) = self.pointing.edge.clone() {
            return self.edge_drag(event, &edge, origin);
        }
        if event.action != 1 || event.button != 1 {
            return Ok(false);
        }
        let front = self
            .pointing
            .areas
            .iter()
            .rev()
            .find(|area| area.mouse && area.contains(event.row, event.col));
        if front.is_some() {
            return Ok(false);
        }
        let edge = self
            .pointing
            .edges
            .iter()
            .find(|edge| {
                let row = local(event.row, edge.rect.row);
                let col = local(event.col, edge.rect.col);
                row >= 0
                    && col >= 0
                    && i128::from(row) < i128::from(edge.rect.rows)
                    && i128::from(col) < i128::from(edge.rect.cols)
            })
            .cloned();
        let Some(edge) = edge else { return Ok(false) };
        let origin = if edge.axis == 1 { event.col } else { event.row };
        self.pointing.edge = Some((edge, origin));
        Ok(true)
    }

    fn edge_drag(
        &mut self,
        event: &wire::Event,
        edge: &crate::geometry::Edge,
        origin: i64,
    ) -> Result<bool, Error> {
        if event.action == 2 {
            self.pointing.edge = None;
            return Ok(true);
        }
        if event.action != 0 {
            return Ok(false);
        }
        let point = if edge.axis == 1 { event.col } else { event.row };
        let share =
            i128::from(edge.share) + i128::from(point) - i128::from(origin);
        let share = u64::try_from(
            share.clamp(i128::from(edge.minimum), i128::from(edge.maximum)),
        )
        .map_err(|_| Error::Invalid)?;
        let host = self.host.clone();
        let ctx = host.own();
        let mut calls: &dyn Calls = &ctx;
        let result = windows::Call(&mut calls, self.cells.windows).share(
            windows::Share {
                revision: edge.revision,
                node: edge.node,
                share,
                total: edge.total,
            },
        );
        if matches!(result, Err(Error::Stale | Error::Gone | Error::Closed)) {
            self.pointing.edge = None;
            return Ok(true);
        }
        result?;
        let revision = self.geometry.current(&ctx)?.revision;
        self.pointing.edge.as_mut().ok_or(Error::Gone)?.0.revision = revision;
        Ok(true)
    }

    fn pointer_area(
        &self,
        rect: Rect,
        border: u64,
        (focusable, mouse): (bool, bool),
        anchor: Rd,
        areas: &mut Vec<Area>,
    ) {
        let Some(layout) = self.layouts.get(rect.window) else { return };
        let Some(metrics) = layout.painted_metrics() else { return };
        areas.push(Area {
            top: rect.row.saturating_sub(
                border + u64::from(self.geometry.panel(rect.window)),
            ),
            rect,
            metrics,
            anchor,
            border,
            focusable,
            mouse,
            scrollbar: layout.editing.get() && self.pane.options.scrollbar,
        });
    }
}

fn local(point: i64, origin: u64) -> i64 {
    let at = i128::from(point) - i128::from(origin);
    i64::try_from(at).unwrap_or(if at < 0 { i64::MIN } else { i64::MAX })
}

fn seek_event(event: &mut wire::Event, row: u64) {
    event.action = 4;
    event.row = i64::try_from(row).unwrap_or(i64::MAX);
    event.col = 0;
    event.button = 0;
    event.dy = 0;
    event.dx = 0;
    event.host_momentum = false;
}

fn seek_drag(event: &mut wire::Event, area: &Area, captured: Option<&Capture>) {
    let Some((origin, top)) = captured.and_then(|capture| capture.seek) else {
        return;
    };
    let delta = i128::from(event.row) - i128::from(origin);
    seek_event(
        event,
        scrollbar::drag(&area.metrics, area.rect.rows, top, delta),
    );
}

const fn raw(event: &wire::Event) -> Result<(), Error> {
    if event.action > 3
        || event.button > 3
        || event.modifiers & !7 != 0
        || event.action == 1 && event.button == 0
        || event.action == 3 && event.button != 0
        || event.action != 3
            && (event.dy != 0 || event.dx != 0 || event.host_momentum)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn track_top(area: &Area, row: i64) -> u64 {
    let (start, length) =
        scrollbar::thumb(&area.metrics, area.rect.rows).unwrap();
    let on = u64::try_from(row).unwrap_or(0);
    if (start..start + length).contains(&on) {
        area.metrics.top
    } else {
        scrollbar::seek(&area.metrics, area.rect.rows, row)
    }
}
