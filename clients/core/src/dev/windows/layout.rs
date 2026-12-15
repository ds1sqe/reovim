//! Read the same geometry plans used to change the layout.

use super::{
    Calls, Dev, Error, NONE, Rd, Vec, fit_weights, geometry, geometry_weights,
    windows,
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
}
