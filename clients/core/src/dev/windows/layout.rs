//! Geometry plans for window commands, focus changes and hints.

use super::{
    Calls, Dev, Error, Kind, NONE, Rd, Vec, fit_weights, geometry,
    geometry_weights, windows,
};

type Plan = Result<Vec<geometry::Weight>, Error>;

impl Dev {
    pub(super) fn focused_layout(
        &self,
        ctx: &dyn Calls,
    ) -> Result<windows::Layout, Error> {
        let window = self.window_id(NONE)?;
        let modal = self.modal_place(ctx)?;
        let neighbour = |direction: &str| {
            modal.map_or_else(
                || self.neighbour(ctx, window, direction.into()),
                Ok,
            )
        };
        let tiled = self.state.borrow().model.leaf(window).is_ok();
        let split = |axis| match self.split_weights(ctx, window, axis, false, 0)
        {
            Ok(_) => Ok(true),
            Err(Error::Busy) => Ok(false),
            Err(e) => Err(e),
        };
        Ok(windows::Layout {
            left: neighbour("left")?,
            down: neighbour("down")?,
            up: neighbour("up")?,
            right: neighbour("right")?,
            columns: tiled && split(1)?,
            rows: tiled && split(2)?,
            grow: tiled && !self.fitted(ctx, window, 0, 0)?.is_empty(),
            equalize: tiled && !self.equalized(ctx)?.is_empty(),
        })
    }

    pub(super) fn split_weights(
        &self,
        mut ctx: &dyn Calls,
        origin: Rd,
        axis: u8,
        before: bool,
        size: u64,
    ) -> Plan {
        let (h, tree) = self.geometry_tree(ctx)?;
        geometry_weights(|after| {
            geometry::Call(&mut ctx, h).split(geometry::Split {
                tree: tree.clone(),
                window: origin,
                axis,
                before,
                size,
                after,
            })
        })
    }

    pub(super) fn fitted(
        &self,
        mut ctx: &dyn Calls,
        window: Rd,
        axis: u8,
        size: u64,
    ) -> Plan {
        let (h, tree) = self.geometry_tree(ctx)?;
        let mut call = geometry::Call(&mut ctx, h);
        let fit = geometry::Fit {
            tree,
            window,
            axis: axis.max(1),
            size,
            after: NONE,
        };
        let mut weights = fit_weights(&mut call, &fit)?;
        if axis == 0 {
            weights.extend(fit_weights(
                &mut call,
                &geometry::Fit { axis: 2, ..fit },
            )?);
        }
        Ok(weights)
    }

    pub(super) fn equalized(&self, mut ctx: &dyn Calls) -> Plan {
        let (h, tree) = self.geometry_tree(ctx)?;
        geometry_weights(|after| {
            geometry::Call(&mut ctx, h)
                .equalize(geometry::Equalize { tree: tree.clone(), after })
        })
    }

    pub(in crate::dev) fn notify_windows(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        self.announce_windows(ctx, false)
    }

    pub(in crate::dev) fn fit_enabled(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        self.announce_windows(ctx, true)
    }

    fn announce_windows(
        &self,
        ctx: &dyn Calls,
        enabled: bool,
    ) -> Result<(), Error> {
        // Focus is already committed. A failed optional fit must not turn
        // a successful move or split into a refusal.
        if let Err(error) = self.fit_new_tile(ctx, enabled) {
            let message =
                alloc::format!("{}autoresize: {error:?}", crate::dev::WARN);
            let log = reovim_sdk::cell::resolve(
                ctx,
                crate::client::ROOT,
                "/sys/log",
            )?;
            reovim_sdk::ops::put(ctx, log, message.into_bytes())?;
        }
        let s = self.state.borrow();
        let mut changed = alloc::vec![s.model.windows, s.model.tabs_home];
        changed.extend(s.model.order.iter().copied());
        changed.extend(s.model.nodes.keys().copied());
        changed.extend(s.panes.keys().copied());
        drop(s);
        for rd in changed {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(())
    }

    // Compare file tiles after the complete change, including any removals.
    // A round trip through a tool must preserve a manual size.
    fn fit_new_tile(
        &self,
        mut ctx: &dyn Calls,
        enabled: bool,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let model = &mut state.model;
        let window = model.active.focused;
        if !enabled && model.last_tile == window {
            return Ok(());
        }
        let Ok(leaf) = model.leaf(window) else { return Ok(()) };
        model.last_tile = window;
        if !model.autoresize
            || model.geometry.is_none()
            || model.active.zoomed != NONE
            || leaf == model.active.root
        {
            return Ok(());
        }
        drop(state);
        let (h, tree) = self.geometry_tree(ctx)?;
        let request =
            geometry::Fit { tree, window, axis: 0, size: 0, after: NONE };
        let mut call = geometry::Call(&mut ctx, h);
        let weights = fit_weights(&mut call, &request)?;
        self.state.borrow_mut().model.weights(weights)
    }
}
