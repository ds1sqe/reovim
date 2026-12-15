//! Debounce the focused projection. Never save or reinstall split weights.
use crate::{Calls, Error, Event, Handle, Kind, Rd, Step, Tui, cell, ops};
use reovim_client_api::windows::{AUTOZOOM, MANUAL_SIZE};

const REST_NS: u64 = 150_000_000;

pub struct Zoom {
    option: (Rd, Handle),
    manual: (Rd, Handle),
    count: u64,
    enabled: bool,
    deadline: Option<u64>,
    drawn: Option<(Rd, Rd, u64)>,
    mapping: u64,
    held: Option<(Rd, Rd, usize)>,
}

fn count(ctx: &dyn Calls, h: Handle) -> Result<u64, Error> {
    core::str::from_utf8(&ops::whole(ctx, h)?)
        .map_err(|_| Error::Invalid)?
        .trim()
        .parse()
        .map_err(|_| Error::Invalid)
}

impl Zoom {
    pub(super) fn open(ctx: &dyn Calls, dev: Rd) -> Result<Self, Error> {
        let root = cell::resolve(ctx, dev, "display/0")?;
        let option =
            ops::lookup(ctx, ops::lookup(ctx, root, "options")?, AUTOZOOM)?;
        let manual =
            ops::lookup(ctx, ops::lookup(ctx, root, "info")?, MANUAL_SIZE)?;
        let handles = ops::watch_all(ctx, &[option, manual])?;
        Ok(Self {
            option: (option, handles[0]),
            manual: (manual, handles[1]),
            enabled: crate::view_options::bool_value(&ops::whole(
                ctx, handles[0],
            )?)?,
            count: count(ctx, handles[1])?,
            deadline: None,
            drawn: None,
            mapping: 0,
            held: None,
        })
    }

    fn update(
        &mut self,
        ctx: &dyn Calls,
        events: &[Event],
    ) -> Result<bool, Error> {
        let changed =
            |rd| events.iter().any(|e| e.rd == rd || e.kind == Kind::Overflow);
        if changed(self.option.0) {
            self.enabled = crate::view_options::bool_value(&ops::whole(
                ctx,
                self.option.1,
            )?)?;
        }
        if !changed(self.manual.0) {
            return Ok(false);
        }
        let new = count(ctx, self.manual.1)?;
        Ok(core::mem::replace(&mut self.count, new) != new)
    }
}

impl Tui {
    pub(super) fn check_zoom(&mut self, events: &[Event]) -> Result<(), Error> {
        let enabled = self.zoom.enabled;
        let manual = self.zoom.update(&self.host.own(), events)?;
        self.moved |= enabled != self.zoom.enabled;
        let changed = self.zoom.drawn.is_some_and(|(window, over, _)| {
            window != self.pane.window
                || self.pane.shown.as_ref().is_none_or(|v| v.over != over)
        });
        if changed || !self.zoom.enabled || self.pane.options.values.wrap {
            self.zoom.held = None;
        } else if manual && self.geometry.zoom_requested() {
            self.zoom.held = self.zoom_subject();
        } else {
            return Ok(());
        }
        if self.cancel_zoom() {
            self.size_panes()?;
        }
        Ok(())
    }

    pub(super) fn cancel_zoom(&mut self) -> bool {
        self.zoom.deadline = None;
        self.zoom.drawn = None;
        let changed = self.geometry.enlarge(None);
        self.moved |= changed;
        changed
    }

    pub(super) fn zoom_drawn(&mut self) -> Result<(), Error> {
        if !self.zoom.enabled
            || self.pane.options.values.wrap
            || !self.geometry.can_widen(self.pane.window)
        {
            self.cancel_zoom();
            return Ok(());
        }
        let Some((over, cursor, mapping)) = self.pane.layout.painted_stamp()
        else {
            self.zoom.drawn = None;
            self.zoom.deadline = None;
            return Ok(());
        };
        let drawn = (self.pane.window, over, cursor);
        let moved = self.zoom.drawn.replace(drawn) != Some(drawn);
        // Remeasure a changed projection without postponing a pending rest.
        let changed =
            core::mem::replace(&mut self.zoom.mapping, mapping) != mapping;
        if moved || (changed && self.zoom.deadline.is_none()) {
            self.restart_zoom()?;
        }
        Ok(())
    }

    pub(super) fn restart_zoom(&mut self) -> Result<(), Error> {
        self.zoom.deadline = if self.zoom.drawn.is_some() {
            Some(self.chrome.now(&self.ctx())?.saturating_add(REST_NS))
        } else {
            None
        };
        Ok(())
    }

    pub(super) fn zoom_wait(&self, maximum: u64) -> Result<u64, Error> {
        let Some(until) = self.zoom.deadline else { return Ok(maximum) };
        let now = self.chrome.now(&self.ctx())?;
        Ok(maximum.min(until.saturating_sub(now).div_ceil(1_000_000)))
    }

    pub(super) fn zoom_tick(&mut self, step: Step) -> Result<Step, Error> {
        if matches!(step, Step::Quit(_))
            || self.zoom_wait(1)? != 0
            || (step == Step::Changed && !self.zoom_current())
        {
            return Ok(step);
        }
        self.zoom.deadline = None;
        let Some((subject, cols)) =
            self.pane.layout.text_width(&self.pane.name)
        else {
            return Ok(step);
        };
        let Some((window, over, _)) = self.zoom.drawn else {
            return Ok(step);
        };
        let subject = (window, over, subject);
        if self.zoom.held == Some(subject) {
            return Ok(step);
        }
        self.zoom.held = None;
        if !self.geometry.zoom_requested()
            && cols <= u64::from(self.pane.size.0)
        {
            return Ok(step);
        }
        if !self.geometry.enlarge(Some((self.pane.window, cols))) {
            return Ok(step);
        }
        let changed = self.size_panes()?;
        if !self.geometry.enlarged() {
            self.geometry.enlarge(None);
        } else if changed {
            self.pane.layout.left.set(0);
        }
        if changed {
            self.stepped()?;
            return Ok(Step::Changed);
        }
        Ok(step)
    }
}
