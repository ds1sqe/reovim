//! Client-independent split tree and focus history.

use super::{BTreeMap, Error, Handle, NONE, Rd, Vec};
use alloc::collections::BTreeSet;
use reovim_client_api::windows::{geometry, tabs, windows};

pub(super) struct Weights(Vec<geometry::Weight>);

pub(super) struct Model {
    pub(super) windows: Rd,
    pub(super) nodes_home: Rd,
    pub(super) tabs_home: Rd,
    pub(super) tab: Rd,
    pub(super) active: TabState,
    pub(super) parked: BTreeMap<Rd, TabState>,
    pub(super) order: Vec<Rd>,
    pub(super) revision: u64,
    pub(super) geometry: Option<Handle>,
    pub(super) autoresize: bool,
    pub(super) autozoom: bool,
    pub(super) last_tile: Rd,
    pub(super) next: u64,
    pub(super) changing: bool,
    pub(super) nodes: BTreeMap<Rd, windows::Node>,
    pub(super) floats: BTreeMap<Rd, windows::Float>,
}

pub(super) struct TabState {
    pub(super) root: Rd,
    pub(super) focused: Rd,
    pub(super) recent: Rd,
    pub(super) zoomed: Rd,
}

impl TabState {
    pub(super) const fn new(root: Rd, focused: Rd) -> Self {
        Self { root, focused, recent: focused, zoomed: NONE }
    }
}

impl Default for Model {
    fn default() -> Self {
        Self {
            windows: NONE,
            nodes_home: NONE,
            tabs_home: NONE,
            tab: NONE,
            active: TabState::new(NONE, NONE),
            parked: BTreeMap::new(),
            order: Vec::new(),
            revision: 0,
            geometry: None,
            autoresize: true,
            autozoom: true,
            last_tile: NONE,
            next: 1,
            changing: false,
            nodes: BTreeMap::new(),
            floats: BTreeMap::new(),
        }
    }
}

impl Model {
    pub(super) const fn current(&self) -> windows::Current {
        windows::Current {
            revision: self.revision,
            tab: self.tab,
            window: self.active.focused,
        }
    }

    pub(super) fn tab(&self, tab: Rd) -> Result<tabs::Tab, Error> {
        let state = if tab == self.tab {
            &self.active
        } else {
            self.parked.get(&tab).ok_or(Error::Gone)?
        };
        Ok(tabs::Tab {
            revision: self.revision,
            root: state.root,
            focused: state.focused,
            zoomed: state.zoomed,
        })
    }

    pub(super) fn node(&self, rd: Rd) -> Result<windows::Node, Error> {
        let mut node = self.nodes.get(&rd).cloned().ok_or(Error::Gone)?;
        node.revision = self.revision;
        Ok(node)
    }

    pub(super) fn ordered(&self) -> Vec<Rd> {
        let mut result = Vec::new();
        let mut pending = alloc::vec![self.active.root];
        while let Some(rd) = pending.pop() {
            ordered_node(self.nodes.get(&rd), &mut pending, &mut result);
        }
        result
    }

    pub(super) fn active_nodes(&self) -> Vec<Rd> {
        self.nodes_under(self.active.root)
    }

    pub(super) fn nodes_under(&self, root: Rd) -> Vec<Rd> {
        let mut result = Vec::new();
        let mut pending = alloc::vec![root];
        while let Some(rd) = pending.pop() {
            result.push(rd);
            branch_nodes(self.nodes.get(&rd), &mut pending);
        }
        result
    }

    pub(super) fn after_close(&self, tab: Rd) -> Result<Rd, Error> {
        let at =
            self.order.iter().position(|rd| *rd == tab).ok_or(Error::Gone)?;
        if self.order.len() == 1 {
            return Err(Error::Busy);
        }
        if self.tab != tab {
            return Ok(self.tab);
        }
        let next = if at + 1 == self.order.len() { at - 1 } else { at + 1 };
        Ok(self.order[next])
    }

    pub(super) fn first_window(&self, rd: Rd) -> Result<Rd, Error> {
        let mut node = self.node(rd)?;
        while node.axis != 0 {
            node = self.node(node.first)?;
        }
        Ok(node.window)
    }

    pub(super) fn leaf(&self, window: Rd) -> Result<Rd, Error> {
        self.nodes
            .iter()
            .find_map(|(rd, node)| {
                (node.axis == 0 && node.window == window).then_some(*rd)
            })
            .ok_or(Error::Gone)
    }

    pub(super) fn parent(&self, rd: Rd) -> Option<Rd> {
        self.nodes.iter().find_map(|(parent, node)| {
            (node.first == rd || node.second == rd).then_some(*parent)
        })
    }

    pub(super) fn focus(&mut self, window: Rd) {
        if window == self.active.focused {
            return;
        }
        self.active.recent = self.active.focused;
        self.active.focused = window;
        self.active.zoomed = NONE;
        self.revision += 1;
    }

    pub(super) fn traversal(
        &self,
        window: Rd,
        direction: &str,
        docks: impl Iterator<Item = Rd>,
    ) -> Result<Rd, Error> {
        if direction.is_empty() {
            return Ok(window);
        }
        let mut order = self.ordered();
        order.extend(docks);
        if direction == "recent" {
            return Ok(self.live_recent(&order));
        }
        if self.floats.contains_key(&window) {
            return match direction {
                "next" | "first" => Ok(order[0]),
                "previous" | "last" => Ok(order[order.len() - 1]),
                _ => Err(Error::Invalid),
            };
        }
        let at =
            order.iter().position(|rd| *rd == window).ok_or(Error::Gone)?;
        let index = match direction {
            "next" => (at + 1) % order.len(),
            "previous" => (at + order.len() - 1) % order.len(),
            "first" => 0,
            "last" => order.len() - 1,
            "recent" => return Ok(self.live_recent(&order)),
            "" => return Ok(window),
            _ => return Err(Error::Invalid),
        };
        Ok(order[index])
    }

    fn live_recent(&self, order: &[Rd]) -> Rd {
        if order.contains(&self.active.recent)
            || self
                .floats
                .get(&self.active.recent)
                .is_some_and(|float| float.focusable)
        {
            self.active.recent
        } else {
            self.active.focused
        }
    }

    pub(super) fn prepare_weights(
        &self,
        weights: Vec<geometry::Weight>,
        split: Option<Rd>,
    ) -> Result<Weights, Error> {
        let active = self.active_nodes().into_iter().collect();
        for weight in &weights {
            validate_weight(self, &active, weight, split)?;
        }
        Ok(Weights(weights))
    }

    pub(super) fn install_weights(&mut self, weights: Weights) {
        self.revision += u64::from(!weights.0.is_empty());
        for weight in weights.0 {
            let node = self
                .nodes
                .get_mut(&weight.node)
                .expect("validated weights retain their nodes during a change");
            node.share = weight.share;
            node.total = weight.total;
        }
    }

    pub(super) fn weights(
        &mut self,
        weights: Vec<geometry::Weight>,
    ) -> Result<(), Error> {
        let prepared = self.prepare_weights(weights, None)?;
        self.install_weights(prepared);
        Ok(())
    }
}

fn ordered_node(
    node: Option<&windows::Node>,
    pending: &mut Vec<Rd>,
    result: &mut Vec<Rd>,
) {
    let Some(node) = node else { return };
    if node.axis == 0 {
        result.push(node.window);
        return;
    }
    pending.extend([node.second, node.first]);
}

fn validate_weight(
    model: &Model,
    active: &BTreeSet<Rd>,
    weight: &geometry::Weight,
    split: Option<Rd>,
) -> Result<(), Error> {
    let node = model.nodes.get(&weight.node).ok_or(Error::Gone)?;
    if !active.contains(&weight.node)
        || (node.axis == 0 && split != Some(weight.node))
        || weight.share == 0
        || weight.share >= weight.total
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn branch_nodes(node: Option<&windows::Node>, pending: &mut Vec<Rd>) {
    let Some(node) = node else { return };
    if node.axis != 0 {
        pending.extend([node.second, node.first]);
    }
}
