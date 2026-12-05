//! Attach a placed window without editing file split weights.

use super::{Calls, Dev, Error, NONE, Rd, format, geometry, open, windows};

impl Dev {
    pub(super) fn modal_place(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<Option<Rd>, Error> {
        let state = self.state.borrow();
        let placed = state
            .panes
            .values()
            .any(|pane| pane.tab == state.model.tab && pane.place.is_some());
        drop(state);
        if !placed {
            return Ok(None);
        }
        let (h, tree) = self.geometry_tree(ctx)?;
        let modal = geometry::Call(&mut ctx, h).modal(tree)?;
        Ok((modal != NONE).then_some(modal))
    }

    pub(super) fn file_destination(&self, mut window: Rd) -> Result<Rd, Error> {
        while self.state.borrow().pane(window)?.place.is_some() {
            window = self.after_window_close(window, false)?;
        }
        Ok(window)
    }

    pub(in crate::dev) fn show_destination(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<Rd, Error> {
        let state = self.state.borrow();
        let Some(place) = &state.pane(window)?.place else {
            return Ok(window);
        };
        let floating = place.place == "float";
        let side = place.place == "side";
        drop(state);
        let dismiss =
            floating || side && self.modal_place(ctx)? == Some(window);
        let target = self.file_destination(window)?;
        self.focus_window(ctx, target)?;
        if dismiss {
            self.close_window(ctx, window)?;
        }
        Ok(target)
    }

    pub(super) fn open_place(
        &self,
        ctx: &dyn Calls,
        mut request: windows::Place,
    ) -> Result<Rd, Error> {
        request.origin = self.window_id(request.origin)?;
        if !matches!(request.place.as_str(), "side" | "bottom" | "float")
            || request.ask.name.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        let s = self.state.borrow();
        let occupied = request.place != "float"
            && s.panes.values().any(|p| {
                p.tab == s.model.tab
                    && p.place
                        .as_ref()
                        .is_some_and(|placed| placed.place == request.place)
            });
        if occupied || s.focus.is_some() {
            return Err(Error::Busy);
        }
        let parent = s.model.windows;
        let number = s.model.next;
        let pane = s.pane(request.origin)?;
        let size = pane.size.clone();
        let ask = if request.ask.target == NONE {
            open::Ask { name: request.ask.name.clone(), ..pane.ask.clone() }
        } else {
            request.ask.clone()
        };
        drop(s);
        let window =
            self.window_cells(ctx, parent, &format!("{number}"), ask.clone())?;
        self.state.borrow_mut().model.next += 1;
        self.state.borrow_mut().pane_mut(window)?.size = size;
        let result = self
            .bind_place(ctx, window, request.origin, &ask)
            .and_then(|()| self.activate_window(window));
        if let Err(error) = result {
            self.retire_window(ctx, window)?;
            return Err(error);
        }
        self.state.borrow_mut().pane_mut(window)?.place = Some(request);
        self.state.borrow_mut().model.focus(window);
        self.notify_windows(ctx)?;
        Ok(window)
    }

    fn bind_place(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        origin: Rd,
        ask: &open::Ask,
    ) -> Result<(), Error> {
        let state = self.state.borrow();
        let region =
            state.pane(origin)?.region.as_ref().ok_or(Error::Closed)?;
        let owner = region.owner.filter(|_| region.name == ask.plugin);
        let name = region.name.clone();
        let keys = state.input_start(window)?;
        drop(state);
        if let Some(owner) = owner {
            return self.split_binding(ctx, window, origin, owner, &name);
        }
        self.given(ctx, window, ask, false, keys)
    }
}
