//! Client-independent split tree and focus history.

use super::{BTreeMap, Error, Handle, NONE, Rd, Vec};
use reovim_client_api::windows::{geometry, tabs, windows};

pub(super) struct Weights(Vec<geometry::Weight>);

pub(super) struct Model {
    pub(super) windows: Rd,
    pub(super) nodes_home: Rd,
    pub(super) tabs_home: Rd,
    pub(super) tab: Rd,
    pub(super) root: Rd,
    pub(super) focused: Rd,
    pub(super) recent: Rd,
    pub(super) zoomed: Rd,
    pub(super) revision: u64,
    pub(super) geometry: Option<Handle>,
    pub(super) next: u64,
    pub(super) changing: bool,
    pub(super) nodes: BTreeMap<Rd, windows::Node>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            windows: NONE,
            nodes_home: NONE,
            tabs_home: NONE,
            tab: NONE,
            root: NONE,
            focused: NONE,
            recent: NONE,
            zoomed: NONE,
            revision: 0,
            geometry: None,
            next: 1,
            changing: false,
            nodes: BTreeMap::new(),
        }
    }
}

impl Model {
    pub(super) const fn current(&self) -> windows::Current {
        windows::Current {
            revision: self.revision,
            tab: self.tab,
            window: self.focused,
        }
    }

    pub(super) fn tab(&self, tab: Rd) -> Result<tabs::Tab, Error> {
        if tab != self.tab {
            return Err(Error::Gone);
        }
        Ok(tabs::Tab {
            revision: self.revision,
            root: self.root,
            focused: self.focused,
            zoomed: self.zoomed,
        })
    }

    pub(super) fn node(&self, rd: Rd) -> Result<windows::Node, Error> {
        let mut node = self.nodes.get(&rd).cloned().ok_or(Error::Gone)?;
        node.revision = self.revision;
        Ok(node)
    }

    pub(super) fn ordered(&self) -> Vec<Rd> {
        let mut result = Vec::new();
        let mut pending = alloc::vec![self.root];
        while let Some(rd) = pending.pop() {
            ordered_node(self.nodes.get(&rd), &mut pending, &mut result);
        }
        result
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
        if window == self.focused {
            return;
        }
        self.recent = self.focused;
        self.focused = window;
        self.zoomed = NONE;
        self.revision += 1;
    }

    pub(super) fn traversal(
        &self,
        window: Rd,
        direction: &str,
    ) -> Result<Rd, Error> {
        let order = self.ordered();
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
        if order.contains(&self.recent) { self.recent } else { self.focused }
    }

    pub(super) fn prepare_weights(
        &self,
        weights: Vec<geometry::Weight>,
        split: Option<Rd>,
    ) -> Result<Weights, Error> {
        for weight in &weights {
            validate_weight(self, weight, split)?;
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
    weight: &geometry::Weight,
    split: Option<Rd>,
) -> Result<(), Error> {
    let node = model.nodes.get(&weight.node).ok_or(Error::Gone)?;
    if (node.axis == 0 && split != Some(weight.node))
        || weight.share == 0
        || weight.share >= weight.total
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
