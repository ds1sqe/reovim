//! Tab reservations and modal areas derived from the same window intents.

use super::{Geometry, geometry, window};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_client_api::NONE;
use reovim_kernel_interface::{Calls, Error, Rd};

pub(super) struct Tool {
    window: Rd,
    name: String,
    pub(super) title: String,
    lines: u64,
    retain: bool,
}

pub(super) struct Places {
    tools: Vec<Tool>,
    revision: u64,
}

impl Geometry {
    pub(super) fn places(
        &self,
        ctx: &dyn Calls,
        revision: u64,
    ) -> Result<Rc<Places>, Error> {
        if let Some(cached) = self.places.borrow().as_ref()
            && cached.revision == revision
        {
            return Ok(cached.clone());
        }
        let tab = self.focused(ctx)?.tab;
        let tools = collect_tools(self, ctx, tab, revision)?;
        let places = Rc::new(Places { tools, revision });
        self.places.replace(Some(places.clone()));
        Ok(places)
    }

    pub(crate) fn tool_title(&self, window: Rd) -> Option<String> {
        let places = self.places.borrow();
        Some(places.as_ref()?.tool(window)?.title.clone())
    }

    pub(crate) fn retain(&self, window: Rd) -> bool {
        self.places
            .borrow()
            .as_ref()
            .and_then(|places| places.tool(window))
            .is_some_and(|tool| tool.retain)
    }

    pub(crate) fn panel(&self, window: Rd) -> bool {
        self.places.borrow().as_ref().is_some_and(|p| p.is_panel(window))
    }

    pub(crate) fn unfocused_sides(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Vec<Rd>, Error> {
        let mut sides = Vec::new();
        for window in self.windows(ctx)? {
            let info = self.manager_call(ctx, |c| c.inspect(window))?;
            sides.extend(unfocused_side(ctx, window, &info)?);
        }
        Ok(sides)
    }

    pub(crate) fn modal_window(
        &self,
        ctx: &dyn Calls,
        revision: u64,
    ) -> Result<Rd, Error> {
        Ok(self.places(ctx, revision)?.modal(self.size.get().0))
    }
}

fn unfocused_side(
    ctx: &dyn Calls,
    window: Rd,
    info: &reovim_client_api::windows::windows::Window,
) -> Result<Option<Rd>, Error> {
    if info.place != "side" {
        return Ok(None);
    }
    let tab: reovim_client_api::windows::tabs::Tab =
        reovim_sdk::decode(&reovim_sdk::ops::bytes(ctx, info.tab)?)?;
    Ok((tab.focused != window).then_some(window))
}

fn collect_tools(
    provider: &Geometry,
    ctx: &dyn Calls,
    tab: Rd,
    revision: u64,
) -> Result<Vec<Tool>, Error> {
    let mut tools = Vec::new();
    for window in provider.windows(ctx)? {
        let info = provider.manager_call(ctx, |call| call.inspect(window))?;
        if info.revision != revision {
            return Err(Error::Stale);
        }
        if info.tab == tab && !info.place.is_empty() {
            tools.push(Tool {
                window,
                name: info.place,
                title: info.title,
                lines: info.content_lines,
                retain: info.retain,
            });
        }
    }
    Ok(tools)
}

impl Places {
    fn tool(&self, window: Rd) -> Option<&Tool> {
        self.tools.iter().find(|t| t.window == window)
    }

    pub(super) fn is_panel(&self, window: Rd) -> bool {
        self.tool(window).is_some()
    }

    pub(super) fn is_side(&self, window: Rd) -> bool {
        self.tool(window).is_some_and(|t| t.name == "side")
    }

    fn side(&self, cols: u64) -> u64 {
        u64::from(cols >= 60 && self.tools.iter().any(|t| t.name == "side"))
            * 40
    }

    fn bottom(&self, rows: u64, screen_rows: u64) -> u64 {
        self.tools.iter().find(|t| t.name == "bottom").map_or(0, |t| {
            t.lines
                .saturating_add(1)
                .min((screen_rows / 3).max(1))
                .min(rows.saturating_sub(1))
        })
    }

    pub(super) fn files(
        &self,
        size: &window::Size,
        screen_rows: u64,
    ) -> window::Size {
        window::Size {
            cols: size.cols - self.side(size.cols),
            rows: size.rows - self.bottom(size.rows, screen_rows),
        }
    }

    pub(super) fn offset(&self, size: &window::Size) -> u64 {
        self.side(size.cols)
    }

    pub(super) fn modal(&self, cols: u64) -> Rd {
        self.tools
            .iter()
            .rev()
            .find(|t| t.name == "float" || (t.name == "side" && cols < 60))
            .map_or(NONE, |t| t.window)
    }

    pub(super) fn areas(
        &self,
        tab: &window::Size,
        screen: &window::Size,
        top: u64,
    ) -> Vec<geometry::Rect> {
        let side = self.side(tab.cols);
        let bottom = self.bottom(tab.rows, screen.rows);
        let mut areas: Vec<_> = self
            .tools
            .iter()
            .filter_map(|tool| {
                let (row, col, rows, cols) = match tool.name.as_str() {
                    "side" if side > 0 => (top, 0, tab.rows - bottom, side),
                    "bottom" => (top + tab.rows - bottom, 0, bottom, tab.cols),
                    _ => centered(screen),
                };
                Some(geometry::Rect {
                    window: tool.window,
                    row: row + 1,
                    col,
                    rows: rows.checked_sub(1)?,
                    cols,
                })
            })
            .collect();
        areas.sort_by_key(|r| r.window == self.modal(tab.cols));
        areas
    }
}

fn centered(screen: &window::Size) -> (u64, u64, u64, u64) {
    if screen.cols < 60 {
        return (0, 0, screen.rows.saturating_sub(1), screen.cols);
    }
    let rows = (screen.rows * 4 / 5).max(1);
    let cols = screen.cols * 4 / 5;
    ((screen.rows - rows) / 2, (screen.cols - cols) / 2, rows, cols)
}
