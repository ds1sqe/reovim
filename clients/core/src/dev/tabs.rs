//! Tab lifecycle over retained window contexts and split trees.

use super::model::TabState;
use super::{Calls, Dev, Error, Flags, Held, Kind, Rd, Vec, open};
use reovim_client_api::windows::tabs;

impl Dev {
    pub(super) fn tab_cells(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        name: &str,
    ) -> Result<Rd, Error> {
        let tab = self.add(ctx, parent, name, (Flags::READ, &[]), Held::Dir)?;
        self.state.borrow_mut().cells.insert(tab, Held::Tab(tab));
        Ok(tab)
    }

    fn select_tab(&self, ctx: &dyn Calls, tab: Rd) -> Result<(), Error> {
        let target = self.state.borrow().model.tab(tab)?.focused;
        if self.state.borrow().model.tab == tab {
            return Ok(());
        }
        self.activate_window(target)?;
        {
            let mut state = self.state.borrow_mut();
            let next = state.model.parked.remove(&tab).ok_or(Error::Gone)?;
            let old = core::mem::replace(&mut state.model.active, next);
            let previous = core::mem::replace(&mut state.model.tab, tab);
            state.model.parked.insert(previous, old);
            state.model.revision += 1;
        }
        self.notify_windows(ctx)
    }

    fn notify_tabs(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let state = self.state.borrow();
        let mut changed = state.model.order.clone();
        changed.extend([state.model.windows, state.model.tabs_home]);
        changed.extend(state.panes.keys().copied());
        drop(state);
        for rd in changed {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(())
    }

    fn create_tab(
        &self,
        ctx: &dyn Calls,
        ask: &open::Ask,
    ) -> Result<Rd, Error> {
        if self.state.borrow().focus.is_some() {
            return Err(Error::Busy);
        }
        let (home, windows, number, revision) = {
            let state = self.state.borrow();
            (
                state.model.tabs_home,
                state.model.windows,
                state.model.next,
                state.model.revision,
            )
        };
        let name = alloc::format!("{number}");
        let tab = self.tab_cells(ctx, home, &name)?;
        let created = self.prepare_tab(ctx, tab, windows, &name, ask);
        let window = match created {
            Ok(window) => window,
            Err(error) => {
                ctx.unregister(tab)?;
                self.state.borrow_mut().cells.remove(&tab);
                return Err(error);
            }
        };
        self.state.borrow_mut().model.order.push(tab);
        if let Err(error) = self.select_tab(ctx, tab) {
            self.remove_tabs(ctx, &[tab])?;
            self.state.borrow_mut().model.revision = revision;
            return Err(error);
        }
        debug_assert_eq!(self.state.borrow().model.active.focused, window);
        Ok(tab)
    }

    fn prepare_tab(
        &self,
        ctx: &dyn Calls,
        tab: Rd,
        windows: Rd,
        name: &str,
        ask: &open::Ask,
    ) -> Result<Rd, Error> {
        let window = self.window_cells(ctx, windows, name, ask.clone())?;
        self.state.borrow_mut().pane_mut(window)?.tab = tab;
        self.state.borrow_mut().model.next += 1;
        let prepared = self.prepare_tab_window(ctx, window, ask);
        let root = match prepared {
            Ok(root) => root,
            Err(error) => {
                self.retire_window(ctx, window)?;
                return Err(error);
            }
        };
        self.state
            .borrow_mut()
            .model
            .parked
            .insert(tab, TabState::new(root, window));
        Ok(window)
    }

    fn prepare_tab_window(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        ask: &open::Ask,
    ) -> Result<Rd, Error> {
        let keys = self.state.borrow().input_start(window)?;
        self.given(ctx, window, ask, false, keys)?;
        self.tree_node(ctx, super::windows::leaf(window))
    }

    fn tab_windows(&self, targets: &[Rd]) -> Vec<Rd> {
        self.state
            .borrow()
            .panes
            .iter()
            .filter_map(|(rd, pane)| targets.contains(&pane.tab).then_some(*rd))
            .collect()
    }

    pub(super) fn close_tab(
        &self,
        ctx: &dyn Calls,
        tab: Rd,
    ) -> Result<(), Error> {
        let next = self.state.borrow().model.after_close(tab)?;
        self.check_windows(&self.tab_windows(&[tab]))?;
        self.select_tab(ctx, next)?;
        self.remove_tabs(ctx, &[tab])?;
        self.notify_tabs(ctx)
    }

    fn remove_tabs(
        &self,
        ctx: &dyn Calls,
        targets: &[Rd],
    ) -> Result<(), Error> {
        let windows = self.tab_windows(targets);
        let mut nodes = Vec::new();
        for tab in targets {
            let state = self.state.borrow();
            nodes.extend(state.model.nodes_under(state.model.tab(*tab)?.root));
        }
        for window in windows {
            self.retire_window(ctx, window)?;
        }
        self.retire_nodes(ctx, &nodes)?;
        for tab in targets {
            ctx.unregister(*tab)?;
            let mut state = self.state.borrow_mut();
            state.cells.remove(tab);
            state.model.parked.remove(tab);
            state.model.order.retain(|rd| rd != tab);
        }
        self.state.borrow_mut().model.revision += 1;
        Ok(())
    }

    fn only_tab(&self, ctx: &dyn Calls, tab: Rd) -> Result<(), Error> {
        let others = {
            let state = self.state.borrow();
            state.model.tab(tab)?;
            state
                .model
                .order
                .iter()
                .copied()
                .filter(|rd| *rd != tab)
                .collect::<Vec<_>>()
        };
        self.check_windows(&self.tab_windows(&others))?;
        self.select_tab(ctx, tab)?;
        if others.is_empty() {
            return Ok(());
        }
        self.remove_tabs(ctx, &others)?;
        self.notify_tabs(ctx)
    }

    fn move_tab(
        &self,
        ctx: &dyn Calls,
        request: &tabs::Move,
    ) -> Result<(), Error> {
        let mut order = self.state.borrow().model.order.clone();
        let at = order
            .iter()
            .position(|tab| *tab == request.tab)
            .ok_or(Error::Gone)?;
        let index = usize::try_from(request.index)
            .unwrap_or(usize::MAX)
            .min(order.len() - 1);
        if at == index {
            return Ok(());
        }
        order.remove(at);
        order.insert(index, request.tab);
        let home = self.state.borrow().model.tabs_home;
        self.host.upgrade().ok_or(Error::Gone)?.order_children(home, &order)?;
        let mut state = self.state.borrow_mut();
        state.model.order = order;
        state.model.revision += 1;
        drop(state);
        self.notify_tabs(ctx)
    }
}

impl tabs::Api for Dev {
    fn create(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        ask: open::Ask,
    ) -> Result<Rd, Error> {
        self.model_change(|| self.create_tab(ctx, &ask))
    }
    fn select(&self, ctx: &dyn Calls, _: Rd, tab: Rd) -> Result<(), Error> {
        self.model_change(|| self.select_tab(ctx, tab))
    }
    fn close(&self, ctx: &dyn Calls, _: Rd, tab: Rd) -> Result<(), Error> {
        self.model_change(|| self.close_tab(ctx, tab))
    }
    fn inspect(
        &self,
        _: &dyn Calls,
        _: Rd,
        tab: Rd,
    ) -> Result<tabs::Tab, Error> {
        self.state.borrow().model.tab(tab)
    }
    fn r#move(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: tabs::Move,
    ) -> Result<(), Error> {
        self.model_change(|| self.move_tab(ctx, &request))
    }
    fn only(&self, ctx: &dyn Calls, _: Rd, tab: Rd) -> Result<(), Error> {
        self.model_change(|| self.only_tab(ctx, tab))
    }
}
