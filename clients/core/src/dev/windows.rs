//! Window resources and logical manager operations; geometry is supplied.

mod places;

use super::{
    Calls, Dev, DriverId, Error, Flags, Handle, Held, Kind, NONE, Pane,
    PanePart, Rd, RefCell, Rights, State, String, Vec, decode, format, open,
    ops, rows, window,
};
use reovim_client_api::windows::{
    command_line, geometry, tabs, window_owner, windows,
};

impl Dev {
    pub(super) fn window_cells(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        name: &str,
        ask: open::Ask,
    ) -> Result<Rd, Error> {
        let flags = Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER);
        let root = self.add(
            ctx,
            parent,
            name,
            (flags, &[window::decl()]),
            Held::Within(NONE, PanePart::Window),
        )?;
        let mut pane = Pane::new(ask);
        pane.tab = self.state.borrow().model.tab;
        self.state.borrow_mut().panes.insert(root, pane);
        self.state
            .borrow_mut()
            .cells
            .insert(root, Held::Within(root, PanePart::Window));
        if let Err(error) = self.window_children(ctx, root) {
            self.remove_window_cells(ctx, root)?;
            return Err(error);
        }
        Ok(root)
    }

    fn window_children(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let one = Flags::READ;
        for (name, part) in [
            ("ask", PanePart::Ask),
            ("size", PanePart::Size),
            ("view", PanePart::View),
            ("current", PanePart::Current),
            ("context", PanePart::Context),
            ("overlay", PanePart::Overlay),
        ] {
            let flags = part_flags(part);
            self.add(ctx, root, name, (flags, &[]), Held::Within(root, part))?;
        }
        self.add(
            ctx,
            root,
            "decoration",
            (
                Flags::READ.union(Flags::WRITE),
                &[reovim_client_api::windows::window_looks::decl()],
            ),
            Held::Within(root, PanePart::Decoration),
        )?;
        self.add(
            ctx,
            root,
            "layout",
            (
                one.union(Flags::WRITE),
                &[
                    rows::decl(),
                    reovim_client_api::windows::pointer_rows::decl(),
                ],
            ),
            Held::Within(root, PanePart::Layout),
        )?;
        let input = self.add(
            ctx,
            root,
            "input",
            (Flags::CONTAINER, &[]),
            Held::Within(root, PanePart::Dir),
        )?;
        self.add(
            ctx,
            input,
            "keyboard",
            (one, &[reovim_client_api::keyboard_consumer::decl()]),
            Held::Within(root, PanePart::Keyboard),
        )?;
        Ok(())
    }

    fn remove_window_cells(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<(), Error> {
        ctx.unregister(window)?;
        let mut s = self.state.borrow_mut();
        s.cells.retain(
            |_, held| !matches!(held, Held::Within(rd, _) if *rd == window),
        );
        s.panes.remove(&window);
        Ok(())
    }

    pub(super) fn install_model(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        windows: Rd,
        zero: Rd,
    ) -> Result<(), Error> {
        let dir = (Flags::CONTAINER.union(Flags::READ), &[][..]);
        let nodes = self.add(ctx, home, "layout", dir, Held::Dir)?;
        let tabs = self.add(
            ctx,
            home,
            "tabs",
            (
                Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
                &[tabs::decl()],
            ),
            Held::Tabs,
        )?;
        let tab = self.tab_cells(ctx, tabs, "0")?;
        {
            let mut s = self.state.borrow_mut();
            s.model.windows = windows;
            s.model.nodes_home = nodes;
            s.model.tabs_home = tabs;
            s.model.tab = tab;
            s.model.order.push(tab);
            s.pane_mut(zero)?.tab = tab;
            s.model.active.focused = zero;
            s.model.active.recent = zero;
        }
        let root = self.tree_node(ctx, leaf(zero))?;
        self.state.borrow_mut().model.active.root = root;
        Ok(())
    }

    pub(super) fn tree_node(
        &self,
        ctx: &dyn Calls,
        node: windows::Node,
    ) -> Result<Rd, Error> {
        let parent = self.state.borrow().model.nodes_home;
        let rd = ctx.register(DriverId(0), parent, None)?;
        ctx.name(rd, Some(&format!("{}", rd.0)))?;
        ctx.report(rd, Flags::READ, &[])?;
        let mut s = self.state.borrow_mut();
        s.cells.insert(rd, Held::TreeNode(rd));
        s.model.nodes.insert(rd, node);
        Ok(rd)
    }

    pub(super) fn window_id(&self, window: Rd) -> Result<Rd, Error> {
        let s = self.state.borrow();
        let window =
            if window == NONE { s.model.active.focused } else { window };
        if s.pane(window)?.tab != s.model.tab {
            return Err(Error::Invalid);
        }
        Ok(window)
    }

    pub(super) fn geometry_tree(
        &self,
        mut ctx: &dyn Calls,
    ) -> Result<(Handle, geometry::Tree), Error> {
        let h = self.state.borrow().model.geometry.ok_or(Error::Unsupported)?;
        let size = geometry::Call(&mut ctx, h).bounds()?;
        let s = self.state.borrow();
        Ok((
            h,
            geometry::Tree {
                root: s.model.active.root,
                revision: s.model.revision,
                zoom: s.model.active.zoomed,
                size,
            },
        ))
    }

    pub(super) fn notify_windows(&self, ctx: &dyn Calls) -> Result<(), Error> {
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

    pub(super) fn owner_call(
        &self,
        owner: Rd,
        rights: Rights,
        run: impl FnOnce(
            &mut window_owner::Call<'_, &dyn Calls>,
        ) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let own = host.own();
        let h = own.open(owner, rights)?;
        let mut ctx: &dyn Calls = &own;
        let result = run(&mut window_owner::Call(&mut ctx, h));
        ops::close(&own, h)?;
        result
    }

    pub(super) fn activate_owner(
        &self,
        owner: Rd,
        window: Rd,
    ) -> Result<(), Error> {
        self.owner_call(owner, Rights::WRITE, |call| call.activate(window))
    }

    pub(super) fn check_windows(&self, windows: &[Rd]) -> Result<(), Error> {
        windows.iter().try_for_each(|&window| self.check_window(window))
    }

    fn check_window(&self, window: Rd) -> Result<(), Error> {
        let owners: Vec<_> = {
            let state = self.state.borrow();
            let pane = state.pane(window)?;
            pane.region
                .iter()
                .chain(pane.parked.values())
                .filter_map(|region| region.owner)
                .collect()
        };
        for owner in owners {
            self.owner_call(owner, Rights::READ, |c| c.check_detach(window))?;
        }
        Ok(())
    }

    pub(super) fn activate_window(&self, window: Rd) -> Result<(), Error> {
        let s = self.state.borrow();
        let old = s.model.active.focused;
        if old == window {
            return Ok(());
        }
        if s.focus.is_some() {
            return Err(Error::Busy);
        }
        let old_owner = s.pane(old)?.region.as_ref().and_then(|r| r.owner);
        let owner = s.pane(window)?.region.as_ref().and_then(|r| r.owner);
        drop(s);
        if let Some(owner) = old_owner.filter(|old| Some(*old) != owner) {
            self.activate_owner(owner, old)?;
        }
        if let Some(owner) = owner {
            self.activate_owner(owner, window)?;
        }
        self.state.borrow_mut().transfer_keys(old, window)
    }

    pub(super) fn focus_window(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<Rd, Error> {
        self.activate_window(window)?;
        self.state.borrow_mut().model.focus(window);
        self.notify_windows(ctx)?;
        Ok(window)
    }
}

impl command_line::Api for Dev {
    fn submit(
        &self,
        mut ctx: &dyn Calls,
        _: Rd,
        request: command_line::Line,
    ) -> Result<(), Error> {
        let state = self.state.borrow();
        let pane = state.pane(request.window)?;
        if state.model.active.focused != request.window {
            return Err(Error::Stale);
        }
        let missing = if pane.parked.is_empty() {
            Error::Unsupported
        } else {
            Error::Stale
        };
        let owner =
            pane.region.as_ref().and_then(|r| r.owner).ok_or(missing)?;
        drop(state);
        if !ops::info(ctx, owner)?.apis.contains(&command_line::hash()) {
            return Err(Error::Unsupported);
        }
        let h = ctx.open(owner, Rights::WRITE)?;
        let result = command_line::Call(&mut ctx, h).submit(request);
        ops::close(ctx, h)?;
        result
    }
}

impl windows::Api for Dev {
    fn facts(
        &self,
        mut ctx: &dyn Calls,
        _: Rd,
        window: Rd,
    ) -> Result<windows::Facts, Error> {
        let state = self.state.borrow();
        let window =
            if window == NONE { state.model.active.focused } else { window };
        let provider = state.pane(window)?.layout.ok_or(Error::Busy)?;
        let focused = state.model.active.focused == window;
        drop(state);
        let mut facts =
            reovim_client_api::windows::pointer_rows::Call(&mut ctx, provider)
                .facts()?;
        facts.focused = focused;
        Ok(facts)
    }

    fn geometry(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        provider: Rd,
    ) -> Result<(), Error> {
        self.model_change(|| self.bind_geometry(ctx, provider))
    }

    fn destination(
        &self,
        _: &dyn Calls,
        _: Rd,
        window: Rd,
    ) -> Result<Rd, Error> {
        let window = if window == NONE {
            self.state.borrow().model.active.focused
        } else {
            window
        };
        self.file_destination(window)
    }

    fn attachment(&self, _: &dyn Calls, _: Rd) -> Result<Rd, Error> {
        let state = self.state.borrow();
        Ok(state
            .opening
            .as_ref()
            .map_or(state.model.active.focused, |opening| opening.window))
    }

    fn current(&self, _: &dyn Calls, _: Rd) -> Result<windows::Current, Error> {
        Ok(self.state.borrow().model.current())
    }

    fn inspect(
        &self,
        _: &dyn Calls,
        _: Rd,
        window: Rd,
    ) -> Result<windows::Window, Error> {
        let s = self.state.borrow();
        let window =
            if window == NONE { s.model.active.focused } else { window };
        let pane = s.pane(window)?;
        let view = decode::<window::View>(&pane.current).ok();
        Ok(windows::Window {
            revision: s.model.revision,
            tab: pane.tab,
            over: pane
                .region
                .as_ref()
                .filter(|region| region.over != NONE)
                .map_or_else(
                    || view.map_or(NONE, |view| view.over),
                    |region| region.over,
                ),
            view: pane.region.as_ref().map_or(NONE, |region| region.rd),
            context: pane_cell(&s, window, PanePart::Context)?,
            layout: pane_cell(&s, window, PanePart::Layout)?,
            kind: 0,
            floating: s.model.floats.contains_key(&window),
            place: pane
                .place
                .as_ref()
                .map(|p| p.place.clone())
                .unwrap_or_default(),
            title: pane
                .place
                .as_ref()
                .map(|p| p.ask.name.clone())
                .unwrap_or_default(),
            retain: pane.place.as_ref().is_some_and(|p| p.retain),
            content_lines: pane.place.as_ref().map_or(0, |p| p.content_lines),
        })
    }

    fn node(
        &self,
        _: &dyn Calls,
        _: Rd,
        node: Rd,
    ) -> Result<windows::Node, Error> {
        self.state.borrow().model.node(node)
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Show,
    ) -> Result<(), Error> {
        self.model_change(|| self.show_window(ctx, &request))
    }

    fn focus(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Focus,
    ) -> Result<Rd, Error> {
        self.model_change(|| self.focus_request(ctx, request))
    }

    fn swap(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Focus,
    ) -> Result<(), Error> {
        self.model_change(|| self.swap_window(ctx, request))
    }

    fn resize(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Resize,
    ) -> Result<(), Error> {
        self.model_change(|| self.resize_window(ctx, &request))
    }

    fn fit(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Fit,
    ) -> Result<(), Error> {
        self.model_change(|| self.fit_window(ctx, &request))
    }

    fn share(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Share,
    ) -> Result<(), Error> {
        self.model_change(|| self.share_node(ctx, &request))
    }

    fn equalize(&self, ctx: &dyn Calls, _: Rd, tab: Rd) -> Result<(), Error> {
        self.model_change(|| self.equalize_tab(ctx, tab))
    }

    fn zoom(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<(), Error> {
        self.model_change(|| self.zoom_window(ctx, window))
    }

    fn place(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Place,
    ) -> Result<Rd, Error> {
        self.model_change(|| self.open_place(ctx, request))
    }

    fn refresh(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Refresh,
    ) -> Result<(), Error> {
        self.model_change(|| self.refresh_place(ctx, request))
    }

    fn split(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Split,
    ) -> Result<Rd, Error> {
        self.model_change(|| self.split_window(ctx, &request))
    }

    fn close(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<(), Error> {
        self.model_change(|| self.close_window(ctx, window))
    }

    fn only(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<(), Error> {
        self.model_change(|| self.only_window(ctx, window))
    }

    fn floating(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: windows::Float,
    ) -> Result<(), Error> {
        self.model_change(|| self.float_window(ctx, request))
    }

    fn tile(&self, ctx: &dyn Calls, _: Rd, window: Rd) -> Result<(), Error> {
        self.model_change(|| self.tile_window(ctx, window))
    }

    fn placement(
        &self,
        _: &dyn Calls,
        _: Rd,
        window: Rd,
    ) -> Result<windows::Placement, Error> {
        let state = self.state.borrow();
        let window =
            if window == NONE { state.model.active.focused } else { window };
        state.pane(window)?;
        Ok(windows::Placement {
            revision: state.model.revision,
            request: state
                .model
                .floats
                .get(&window)
                .cloned()
                .ok_or(Error::Invalid)?,
        })
    }
}

fn part_flags(part: PanePart) -> Flags {
    if part == PanePart::Size {
        return Flags::READ.union(Flags::WRITE);
    }
    Flags::READ
}

pub(super) const fn leaf(window: Rd) -> windows::Node {
    windows::Node {
        revision: 0,
        axis: 0,
        window,
        first: NONE,
        second: NONE,
        share: 0,
        total: 0,
    }
}

fn pane_cell(state: &State, window: Rd, part: PanePart) -> Result<Rd, Error> {
    state
        .cells
        .iter()
        .find_map(|(rd, held)| {
            (*held == Held::Within(window, part)).then_some(*rd)
        })
        .ok_or(Error::Gone)
}

struct ModelChange<'a>(&'a RefCell<State>);

impl Drop for ModelChange<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().model.changing = false;
    }
}

impl Dev {
    pub(super) fn model_change<T>(
        &self,
        run: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut s = self.state.borrow_mut();
        if s.model.changing {
            return Err(Error::Busy);
        }
        s.model.changing = true;
        drop(s);
        let _change = ModelChange(&self.state);
        run()
    }

    fn split_window(
        &self,
        mut ctx: &dyn Calls,
        request: &windows::Split,
    ) -> Result<Rd, Error> {
        let origin = self.window_id(request.window)?;
        if !matches!(request.axis, 1 | 2) {
            return Err(Error::Invalid);
        }
        let (owner, name, ask, parent, number, size) =
            self.split_origin(origin, &request.ask)?;
        let (h, tree) = self.geometry_tree(ctx)?;
        let weights = geometry_weights(|after| {
            geometry::Call(&mut ctx, h).split(geometry::Split {
                tree: tree.clone(),
                window: origin,
                axis: request.axis,
                before: request.before,
                size: request.size,
                after,
            })
        })?;
        let at = self.state.borrow().model.leaf(origin)?;
        let weights =
            self.state.borrow().model.prepare_weights(weights, Some(at))?;
        let root = self.window_cells(ctx, parent, &format!("{number}"), ask)?;
        self.state.borrow_mut().pane_mut(root)?.size = size;
        self.state.borrow_mut().model.next += 1;
        if let Err(error) = self.split_binding(ctx, root, origin, owner, &name)
        {
            self.retire_window(ctx, root)?;
            return Err(error);
        }
        if let Err(error) = self.split_tree(
            ctx,
            origin,
            root,
            request.axis,
            request.before,
            weights,
        ) {
            self.retire_window(ctx, root)?;
            return Err(error);
        }
        self.notify_windows(ctx)?;
        Ok(root)
    }

    fn split_origin(
        &self,
        origin: Rd,
        request: &open::Ask,
    ) -> Result<(Rd, String, open::Ask, Rd, u64, window::Size), Error> {
        let s = self.state.borrow();
        if s.focus.is_some() {
            return Err(Error::Busy);
        }
        let pane = s.pane(origin)?;
        if pane.place.is_some() {
            return Err(Error::Invalid);
        }
        let region = pane.region.as_ref().ok_or(Error::Closed)?;
        let owner = region.owner.ok_or(Error::Unsupported)?;
        if !request.plugin.is_empty() && request.plugin != region.name {
            return Err(Error::Unsupported);
        }
        let mut ask = if request.target == NONE {
            pane.ask.clone()
        } else {
            request.clone()
        };
        ask.plugin.clone_from(&region.name);
        ask.line = request.line;
        ask.locator.clone_from(&request.locator);
        Ok((
            owner,
            region.name.clone(),
            ask,
            s.model.windows,
            s.model.next,
            pane.size.clone(),
        ))
    }

    fn split_binding(
        &self,
        ctx: &dyn Calls,
        window: Rd,
        origin: Rd,
        owner: Rd,
        name: &str,
    ) -> Result<(), Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let own = host.own();
        let h = own.open(owner, Rights::WRITE)?;
        let mut calls: &dyn Calls = &own;
        let keys = self.state.borrow().input_start(window)?;
        let view = self.opening(window, keys, || {
            window_owner::Call(&mut calls, h)
                .attach(window_owner::Attach { window, origin })
        });
        ops::close(&own, h)?;
        let (view, keyboard) = view?;
        let binding = Self::binding(ctx, name, Some(owner), view, keyboard)?;
        self.state.borrow_mut().pane_mut(window)?.region = Some(binding);
        self.bind_context(ctx, window)
    }

    pub(super) fn split_tree(
        &self,
        ctx: &dyn Calls,
        origin: Rd,
        window: Rd,
        axis: u8,
        before: bool,
        weights: super::model::Weights,
    ) -> Result<(), Error> {
        let at = self.state.borrow().model.leaf(origin)?;
        let old = self.state.borrow().model.node(at)?;
        let original = self.tree_node(ctx, old)?;
        let added = match self.tree_node(ctx, leaf(window)) {
            Ok(added) => added,
            Err(error) => {
                self.retire_nodes(ctx, &[original])?;
                return Err(error);
            }
        };
        let (first, second) =
            if before { (added, original) } else { (original, added) };
        if let Err(error) = self.activate_window(window) {
            self.retire_nodes(ctx, &[original, added])?;
            return Err(error);
        }
        let mut s = self.state.borrow_mut();
        s.model.nodes.insert(
            at,
            windows::Node {
                revision: 0,
                axis,
                window: NONE,
                first,
                second,
                share: 1,
                total: 2,
            },
        );
        s.model.install_weights(weights);
        s.model.active.zoomed = NONE;
        s.model.focus(window);
        Ok(())
    }

    fn close_window(&self, ctx: &dyn Calls, window: Rd) -> Result<(), Error> {
        let state = self.state.borrow();
        let window =
            if window == NONE { state.model.active.focused } else { window };
        let pane = state.pane(window)?;
        let focused = state.model.tab(pane.tab)?.focused;
        if pane.tab != state.model.tab
            && (pane.place.is_none() || window == focused)
        {
            return Err(Error::Invalid);
        }
        let tiled =
            pane.place.is_none() && !state.model.floats.contains_key(&window);
        drop(state);
        if tiled && self.state.borrow().model.ordered().len() == 1 {
            let tab = self.state.borrow().model.tab;
            return self.close_tab(ctx, tab);
        }
        let retired = self.dependents(&[window]);
        self.check_windows(&retired)?;
        if retired.contains(&focused) {
            self.window_id(window)?;
            let target = self.after_window_close(window, tiled)?;
            self.focus_window(ctx, target)?;
        }
        if tiled {
            self.untile(ctx, window)?;
        }
        for target in retired.into_iter().rev() {
            self.retire_window(ctx, target)?;
        }
        self.state.borrow_mut().model.revision += 1;
        self.notify_windows(ctx)
    }

    fn after_window_close(&self, window: Rd, tiled: bool) -> Result<Rd, Error> {
        let state = self.state.borrow();
        if !tiled {
            let pane = state.pane(window)?;
            let origin = pane.place.as_ref().map(|p| p.origin);
            let tab = state.model.tab(pane.tab)?;
            return origin
                .filter(|rd| state.panes.contains_key(rd))
                .map_or_else(|| state.model.first_window(tab.root), Ok);
        }
        let leaf = state.model.leaf(window)?;
        let parent = state.model.parent(leaf).ok_or(Error::Busy)?;
        let node = state.model.node(parent)?;
        let sibling = if node.first == leaf { node.second } else { node.first };
        state.model.first_window(sibling)
    }

    fn only_window(&self, ctx: &dyn Calls, window: Rd) -> Result<(), Error> {
        let window = self.window_id(window)?;
        if self.state.borrow().pane(window)?.place.is_some()
            || self.state.borrow().model.floats.contains_key(&window)
        {
            return Err(Error::Invalid);
        }
        let (others, nodes, root) = {
            let s = self.state.borrow();
            let others: Vec<_> = s
                .model
                .ordered()
                .into_iter()
                .filter(|rd| *rd != window)
                .collect();
            let nodes: Vec<_> = s
                .model
                .active_nodes()
                .into_iter()
                .filter(|rd| *rd != s.model.active.root)
                .collect();
            (others, nodes, s.model.active.root)
        };
        if others.is_empty() {
            return Ok(());
        }
        let others = self.dependents(&others);
        self.check_windows(&others)?;
        self.focus_window(ctx, window)?;
        let mut s = self.state.borrow_mut();
        for node in &nodes {
            s.model.nodes.remove(node);
        }
        s.model.nodes.insert(root, leaf(window));
        s.model.active.zoomed = NONE;
        s.model.revision += 1;
        drop(s);
        let mut result = Ok(());
        for other in others {
            let retired = self.retire_window(ctx, other);
            result = result.and(retired);
        }
        let retired = self.retire_nodes(ctx, &nodes);
        let changed = self.notify_windows(ctx);
        result.and(retired).and(changed)
    }

    pub(super) fn retire_window(
        &self,
        ctx: &dyn Calls,
        window: Rd,
    ) -> Result<(), Error> {
        self.state.borrow_mut().model.floats.remove(&window);
        let pane = self.state.borrow_mut().panes.remove(&window);
        let Some(pane) = pane else { return Ok(()) };
        let mut result = pane.layout.map_or(Ok(()), |h| ops::close(ctx, h));
        for region in pane.parked.values().chain(pane.region.as_ref()) {
            let closed = ops::close(ctx, region.view);
            let detached = self.retire_context(ctx, window, region);
            result = result.and(closed).and(detached);
        }
        let retired = ctx.unregister(window);
        self.state.borrow_mut().cells.retain(
            |_, held| !matches!(held, Held::Within(rd, _) if *rd == window),
        );
        result.and(retired)
    }

    fn retire_context(
        &self,
        _: &dyn Calls,
        window: Rd,
        region: &super::Region,
    ) -> Result<(), Error> {
        if let Some(owner) = region.owner {
            self.owner_call(owner, Rights::WRITE, |call| call.detach(window))?;
        }
        let s = self.state.borrow();
        let used = s.panes.values().any(|pane| {
            pane.region
                .iter()
                .chain(pane.parked.values())
                .any(|bound| bound.name == region.name)
        });
        drop(s);
        if !used {
            self.host.upgrade().ok_or(Error::Gone)?.shed(&region.name)?;
        }
        Ok(())
    }

    pub(super) fn retire_nodes(
        &self,
        ctx: &dyn Calls,
        nodes: &[Rd],
    ) -> Result<(), Error> {
        let mut result = Ok(());
        for rd in nodes {
            let retired = ctx.unregister(*rd);
            result = result.and(retired);
            let mut s = self.state.borrow_mut();
            s.cells.remove(rd);
            s.model.nodes.remove(rd);
        }
        result
    }
}

impl Dev {
    fn bind_geometry(
        &self,
        ctx: &dyn Calls,
        provider: Rd,
    ) -> Result<(), Error> {
        if self.state.borrow().model.geometry.is_some() {
            return Err(Error::Busy);
        }
        let info = ops::info(ctx, provider)?;
        if !info.flags.contains(Flags::READ)
            || !info.apis.contains(&geometry::hash())
        {
            return Err(Error::Invalid);
        }
        let h = ctx.open(provider, Rights::READ)?;
        self.state.borrow_mut().model.geometry = Some(h);
        Ok(())
    }
    fn show_window(
        &self,
        ctx: &dyn Calls,
        request: &windows::Show,
    ) -> Result<(), Error> {
        let window = self.window_id(request.window)?;
        let window = self.show_destination(ctx, window)?;
        let keys = self.state.borrow().input_start(window)?;
        self.given(ctx, window, &request.ask, true, keys)?;
        self.notify_windows(ctx)
    }
    fn focus_request(
        &self,
        ctx: &dyn Calls,
        request: windows::Focus,
    ) -> Result<Rd, Error> {
        let window = self.window_id(request.window)?;
        if let Some(modal) = self.modal_place(ctx)? {
            return self.focus_window(ctx, modal);
        }
        let target = if matches!(
            request.direction.as_str(),
            "left" | "right" | "up" | "down"
        ) {
            self.neighbour(ctx, window, request.direction)?
        } else {
            self.traverse(window, &request.direction)?
        };
        self.window_id(target)?;
        self.focusable(target)?;
        self.focus_window(ctx, target)
    }
    fn traverse(&self, window: Rd, direction: &str) -> Result<Rd, Error> {
        let state = self.state.borrow();
        let docks = state
            .panes
            .iter()
            .filter(|(_, pane)| {
                pane.tab == state.model.tab && pane.place.is_some()
            })
            .map(|(&rd, _)| rd);
        state.model.traversal(window, direction, docks)
    }

    fn neighbour(
        &self,
        mut ctx: &dyn Calls,
        window: Rd,
        direction: String,
    ) -> Result<Rd, Error> {
        let (h, tree) = self.geometry_tree(ctx)?;
        geometry::Call(&mut ctx, h).neighbour(geometry::Neighbour {
            tree,
            window,
            direction,
        })
    }

    fn swap_window(
        &self,
        ctx: &dyn Calls,
        request: windows::Focus,
    ) -> Result<(), Error> {
        let window = self.window_id(request.window)?;
        if !matches!(
            request.direction.as_str(),
            "left" | "right" | "up" | "down"
        ) {
            return Err(Error::Invalid);
        }
        let other = self.neighbour(ctx, window, request.direction)?;
        self.window_id(other)?;
        let mut state = self.state.borrow_mut();
        if state.pane(window)?.place.is_some()
            || state.pane(other)?.place.is_some()
        {
            return Err(Error::Denied);
        }
        let model = &mut state.model;
        let a = model.leaf(window)?;
        let b = model.leaf(other)?;
        if a == b {
            return Ok(());
        }
        model.nodes.get_mut(&a).expect("validated leaf").window = other;
        model.nodes.get_mut(&b).expect("validated leaf").window = window;
        model.revision += 1;
        drop(state);
        self.notify_windows(ctx)
    }

    fn share_node(
        &self,
        ctx: &dyn Calls,
        request: &windows::Share,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        if state.model.revision != request.revision {
            return Err(Error::Stale);
        }
        let weights = state.model.prepare_weights(
            alloc::vec![geometry::Weight {
                node: request.node,
                share: request.share,
                total: request.total,
            }],
            None,
        )?;
        state.model.install_weights(weights);
        drop(state);
        self.notify_windows(ctx)
    }

    fn resize_window(
        &self,
        mut ctx: &dyn Calls,
        request: &windows::Resize,
    ) -> Result<(), Error> {
        let window = self.window_id(request.window)?;
        let (h, tree) = self.geometry_tree(ctx)?;
        let weights = geometry_weights(|after| {
            geometry::Call(&mut ctx, h).resize(geometry::Resize {
                tree: tree.clone(),
                window,
                cols: request.cols,
                rows: request.rows,
                after,
            })
        })?;
        self.state.borrow_mut().model.weights(weights)?;
        self.notify_windows(ctx)
    }
    fn fit_window(
        &self,
        mut ctx: &dyn Calls,
        request: &windows::Fit,
    ) -> Result<(), Error> {
        let window = self.window_id(request.window)?;
        if !matches!((request.axis, request.size), (0, 0) | (1 | 2, _)) {
            return Err(Error::Invalid);
        }
        let (h, tree) = self.geometry_tree(ctx)?;
        let mut call = geometry::Call(&mut ctx, h);
        let fit = geometry::Fit {
            tree,
            window,
            axis: request.axis.max(1),
            size: request.size,
            after: NONE,
        };
        let mut weights = fit_weights(&mut call, &fit)?;
        if request.axis == 0 {
            weights.extend(fit_weights(
                &mut call,
                &geometry::Fit { axis: 2, ..fit },
            )?);
        }
        self.state.borrow_mut().model.weights(weights)?;
        self.notify_windows(ctx)
    }
    fn equalize_tab(&self, mut ctx: &dyn Calls, tab: Rd) -> Result<(), Error> {
        if tab != NONE && tab != self.state.borrow().model.tab {
            return Err(Error::Gone);
        }
        let (h, tree) = self.geometry_tree(ctx)?;
        let weights = geometry_weights(|after| {
            geometry::Call(&mut ctx, h)
                .equalize(geometry::Equalize { tree: tree.clone(), after })
        })?;
        self.state.borrow_mut().model.weights(weights)?;
        self.notify_windows(ctx)
    }
    fn zoom_window(&self, ctx: &dyn Calls, window: Rd) -> Result<(), Error> {
        let window = self.window_id(window)?;
        if self.state.borrow().model.floats.contains_key(&window)
            || self.state.borrow().pane(window)?.place.is_some()
        {
            return Err(Error::Invalid);
        }
        let mut s = self.state.borrow_mut();
        s.model.active.zoomed =
            if s.model.active.zoomed == window { NONE } else { window };
        s.model.revision += 1;
        drop(s);
        self.notify_windows(ctx)
    }
}

fn fit_weights(
    call: &mut geometry::Call<'_, &dyn Calls>,
    request: &geometry::Fit,
) -> Result<Vec<geometry::Weight>, Error> {
    geometry_weights(|after| {
        call.fit(geometry::Fit { after, ..request.clone() })
    })
}

pub(super) fn geometry_weights(
    mut read: impl FnMut(Rd) -> Result<geometry::Weights, Error>,
) -> Result<Vec<geometry::Weight>, Error> {
    let mut result = Vec::new();
    let mut seen = alloc::collections::BTreeSet::new();
    let mut after = NONE;
    loop {
        let page = read(after)?;
        validate_page(&page, &mut seen)?;
        result.extend(page.items);
        if page.next == NONE {
            return Ok(result);
        }
        after = page.next;
    }
}

fn validate_page(
    page: &geometry::Weights,
    seen: &mut alloc::collections::BTreeSet<Rd>,
) -> Result<(), Error> {
    if page.next != NONE
        && page.items.last().is_none_or(|weight| weight.node != page.next)
    {
        return Err(Error::Invalid);
    }
    if page.items.iter().any(|weight| !seen.insert(weight.node)) {
        return Err(Error::Invalid);
    }
    Ok(())
}
