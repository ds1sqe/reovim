//! Floating ownership and lifecycle, without screen coordinates.

use super::{Calls, Dev, Error, NONE, Rd, Vec};
use reovim_client_api::windows::{geometry, windows};

impl Dev {
    pub(super) fn focusable(&self, window: Rd) -> Result<(), Error> {
        if self
            .state
            .borrow()
            .model
            .floats
            .get(&window)
            .is_some_and(|float| !float.focusable)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn validate_float(&self, request: &windows::Float) -> Result<(), Error> {
        if request.width == 0
            || request.height == 0
            || request.at > 1
            || request.corner > 3
            || (request.at == 1 && request.anchor == NONE)
        {
            return Err(Error::Invalid);
        }
        if request.focusable
            && self.state.borrow().pane(request.window)?.bar.is_some()
        {
            return Err(Error::Invalid);
        }
        let mut anchor = request.anchor;
        while anchor != NONE {
            anchor = self.next_anchor(request.window, anchor)?;
        }
        Ok(())
    }

    fn next_anchor(&self, window: Rd, anchor: Rd) -> Result<Rd, Error> {
        self.window_id(anchor)?;
        if anchor == window {
            return Err(Error::Invalid);
        }
        Ok(self
            .state
            .borrow()
            .model
            .floats
            .get(&anchor)
            .map_or(NONE, |float| float.anchor))
    }

    pub(super) fn float_window(
        &self,
        ctx: &dyn Calls,
        mut request: windows::Float,
    ) -> Result<(), Error> {
        request.window = self.window_id(request.window)?;
        if self.state.borrow().pane(request.window)?.place.is_some() {
            return Err(Error::Invalid);
        }
        self.validate_float(&request)?;
        let tiled =
            !self.state.borrow().model.floats.contains_key(&request.window);
        if tiled && self.state.borrow().model.ordered().len() == 1 {
            return Err(Error::Busy);
        }
        if !request.focusable
            && self.state.borrow().model.active.focused == request.window
        {
            let target = self
                .state
                .borrow()
                .model
                .ordered()
                .into_iter()
                .find(|rd| *rd != request.window)
                .ok_or(Error::Busy)?;
            self.focus_window(ctx, target)?;
        }
        if tiled {
            self.untile(ctx, request.window)?;
        }
        let mut state = self.state.borrow_mut();
        state.model.floats.insert(request.window, request);
        state.model.active.zoomed = NONE;
        state.model.revision += 1;
        drop(state);
        self.notify_windows(ctx)
    }

    pub(super) fn untile(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<(), Error> {
        let state = self.state.borrow();
        let leaf = state.model.leaf(window)?;
        let parent = state.model.parent(leaf).ok_or(Error::Busy)?;
        let node = state.model.node(parent)?;
        let sibling = if node.first == leaf { node.second } else { node.first };
        let survivor = state.model.node(sibling)?;
        drop(state);
        self.state.borrow_mut().model.nodes.insert(parent, survivor);
        self.retire_nodes(ctx, &[leaf, sibling])
    }

    pub(super) fn tile_window(
        &self,
        mut ctx: &dyn Calls,
        window: Rd,
    ) -> Result<(), Error> {
        let window = self.window_id(window)?;
        if !self.state.borrow().model.floats.contains_key(&window)
            || self.state.borrow().pane(window)?.bar.is_some()
        {
            return Err(Error::Invalid);
        }
        let origin = {
            let state = self.state.borrow();
            let order = state.model.ordered();
            [state.model.active.focused, state.model.active.recent]
                .into_iter()
                .find(|rd| order.contains(rd))
                .unwrap_or(order[0])
        };
        let (h, tree) = self.geometry_tree(ctx)?;
        let weights = super::windows::geometry_weights(|after| {
            geometry::Call(&mut ctx, h).split(geometry::Split {
                tree: tree.clone(),
                window: origin,
                axis: 2,
                before: false,
                size: 0,
                after,
            })
        })?;
        let at = self.state.borrow().model.leaf(origin)?;
        let weights =
            self.state.borrow().model.prepare_weights(weights, Some(at))?;
        self.split_tree(ctx, origin, window, 2, false, weights)?;
        self.state.borrow_mut().model.floats.remove(&window);
        self.notify_windows(ctx)
    }

    pub(super) fn dependents(&self, roots: &[Rd]) -> Vec<Rd> {
        let mut result = roots.to_vec();
        let mut at = 0;
        while at < result.len() {
            let anchor = result[at];
            let state = self.state.borrow();
            result.extend(state.model.floats.iter().filter_map(
                |(rd, float)| (float.anchor == anchor).then_some(*rd),
            ));
            at += 1;
        }
        result
    }
}
