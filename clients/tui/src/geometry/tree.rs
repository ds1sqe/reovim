//! Cell calculations over the Client's logical tree.

mod growth;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use reovim_client_api::windows::{geometry, windows};
use reovim_client_api::{NONE, window};
use reovim_kernel_interface::{Error, Rd};

// nvim's default winwidth, preferred only when equalizing focused columns.
const PREFERRED_COLUMNS: u64 = 20;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Slot {
    Resource(Rd),
    Original,
    Added,
}

#[derive(Clone)]
struct Node {
    resource: Option<Rd>,
    window: Rd,
    axis: u8,
    first: Slot,
    second: Slot,
    share: u64,
    total: u64,
}

#[derive(Clone)]
pub(super) struct Tree {
    root: Slot,
    nodes: BTreeMap<Slot, Node>,
    order: Vec<Slot>,
    units: BTreeMap<Slot, (u64, u64)>,
}

pub(super) struct Allocation {
    pub areas: BTreeMap<Slot, geometry::Rect>,
    pub windows: Vec<geometry::Rect>,
}

enum Sizing<'a> {
    Fractions,
    Equal(&'a BTreeSet<Slot>, &'a BTreeSet<Slot>),
    Requested(u8, &'a BTreeMap<Slot, u64>),
}

impl Tree {
    pub fn new(
        root: Rd,
        nodes: BTreeMap<Rd, windows::Node>,
        order: Vec<Rd>,
    ) -> Result<Self, Error> {
        let nodes = nodes
            .into_iter()
            .map(|(rd, node)| {
                (
                    Slot::Resource(rd),
                    Node {
                        resource: Some(rd),
                        window: node.window,
                        axis: node.axis,
                        first: Slot::Resource(node.first),
                        second: Slot::Resource(node.second),
                        share: node.share,
                        total: node.total,
                    },
                )
            })
            .collect();
        let mut tree = Self {
            root: Slot::Resource(root),
            nodes,
            order: order.into_iter().map(Slot::Resource).collect(),
            units: BTreeMap::new(),
        };
        tree.measure()?;
        Ok(tree)
    }

    fn measure(&mut self) -> Result<(), Error> {
        self.units.clear();
        for slot in self.order.iter().rev() {
            let units = node_units(&self.nodes[slot], &self.units)?;
            self.units.insert(*slot, units);
        }
        Ok(())
    }

    pub fn allocate(&self, size: &window::Size) -> Result<Allocation, Error> {
        self.allocation(size, &Sizing::Fractions)
    }

    pub fn edges(
        &self,
        size: &window::Size,
        revision: u64,
    ) -> Result<Vec<super::Edge>, Error> {
        let allocation = self.allocate(size)?;
        self.order
            .iter()
            .filter(|rd| self.nodes[rd].axis != 0)
            .map(|rd| self.edge(*rd, &allocation, revision))
            .collect()
    }

    fn edge(
        &self,
        rd: Slot,
        allocation: &Allocation,
        revision: u64,
    ) -> Result<super::Edge, Error> {
        let node = &self.nodes[&rd];
        let mut rect = allocation.areas[&rd].clone();
        let total = extent(&rect, node.axis) - 1;
        let share = extent(&allocation.areas[&node.first], node.axis);
        if node.axis == 1 {
            rect.col += share;
            rect.cols = 1;
        } else {
            rect.row += share;
            rect.rows = 1;
        }
        Ok(super::Edge {
            node: node.resource.ok_or(Error::Invalid)?,
            rect,
            axis: node.axis,
            share,
            total,
            minimum: self.minimum(node.first, node.axis)?,
            maximum: total - self.minimum(node.second, node.axis)?,
            revision,
        })
    }

    pub fn equalize(
        &self,
        size: &window::Size,
        window: Rd,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let focus = self.leaf(window)?;
        let selected = self.order.iter().copied().collect();
        self.equal_weights(size, focus, &selected, true)
    }

    fn equal_weights(
        &self,
        size: &window::Size,
        focus: Slot,
        selected: &BTreeSet<Slot>,
        preferred: bool,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let path = self.path(focus);
        let allocation =
            self.allocation(size, &Sizing::Equal(selected, &path))?;
        let weights = self.weights(&allocation, selected.iter().copied())?;
        if !preferred || allocation.areas[&focus].cols >= PREFERRED_COLUMNS {
            return Ok(weights);
        }
        let mut changed = self.clone();
        changed.apply(&weights)?;
        let extra = changed.fit_leaf(size, focus, 1, PREFERRED_COLUMNS)?;
        Ok(merged(weights, extra))
    }

    fn path(&self, mut child: Slot) -> BTreeSet<Slot> {
        let mut path = BTreeSet::new();
        path.insert(child);
        while let Some(parent) = self.parent(child) {
            path.insert(parent);
            child = parent;
        }
        path
    }

    pub fn fit(
        &self,
        size: &window::Size,
        window: Rd,
        axis: u8,
        desired: u64,
    ) -> Result<Vec<geometry::Weight>, Error> {
        if axis == 0 && desired == 0 {
            return self.grow(size, window);
        }
        if !matches!(axis, 1 | 2) {
            return Err(Error::Invalid);
        }
        self.fit_leaf(size, self.leaf(window)?, axis, desired)
    }

    fn fit_leaf(
        &self,
        size: &window::Size,
        leaf: Slot,
        axis: u8,
        desired: u64,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let before = self.allocate(size)?;
        let desired =
            if desired == 0 { dimension(size, axis) } else { desired };
        let desired = desired.min(dimension(size, axis));
        let (needs, branches) = self.demands(&before, leaf, axis, desired)?;
        let after = self.allocation(size, &Sizing::Requested(axis, &needs))?;
        self.weights(&after, branches)
    }

    pub fn split(
        &self,
        size: &window::Size,
        request: &geometry::Split,
    ) -> Result<Vec<geometry::Weight>, Error> {
        if !matches!(request.axis, 1 | 2) {
            return Err(Error::Invalid);
        }
        let at = self.leaf(request.window)?;
        let before = self.allocate(size)?;
        let length = extent(&before.areas[&at], request.axis);
        if length < 3 {
            return Err(Error::Busy);
        }
        let mut planned = self.clone();
        planned.divide_leaf(at, request, length)?;
        let weights = if request.size == 0 {
            let selected = planned.split_component(at, request.axis);
            planned.equal_weights(
                size,
                Slot::Added,
                &selected,
                request.axis == 1,
            )?
        } else {
            planned.fit_leaf(size, Slot::Added, request.axis, request.size)?
        };
        planned.apply(&weights)?;
        let allocated = planned.allocate(size)?;
        let source = planned.actual_weight(&allocated, at)?;
        Ok(merged(weights, alloc::vec![source]))
    }

    fn divide_leaf(
        &mut self,
        at: Slot,
        request: &geometry::Split,
        length: u64,
    ) -> Result<(), Error> {
        let mut original = self.nodes[&at].clone();
        original.resource = None;
        let mut added = original.clone();
        added.window = NONE;
        self.nodes.insert(Slot::Original, original);
        self.nodes.insert(Slot::Added, added);
        let (first, second) = if request.before {
            (Slot::Added, Slot::Original)
        } else {
            (Slot::Original, Slot::Added)
        };
        let total = length - 1;
        let new = total.div_ceil(2);
        let share = if request.before { new } else { total - new };
        let node = self.nodes.get_mut(&at).ok_or(Error::Gone)?;
        node.axis = request.axis;
        node.window = NONE;
        node.first = first;
        node.second = second;
        node.share = share;
        node.total = total;
        let position = self
            .order
            .iter()
            .position(|slot| *slot == at)
            .ok_or(Error::Gone)?;
        let position = position + 1;
        self.order.splice(position..position, [first, second]);
        self.measure()
    }

    fn split_component(&self, at: Slot, axis: u8) -> BTreeSet<Slot> {
        let mut root = at;
        let mut node = at;
        while let Some(parent) = self.parent(node) {
            let matching = (self.nodes[&parent].axis == axis).then_some(parent);
            root = matching.unwrap_or(root);
            node = parent;
        }
        let mut result = BTreeSet::new();
        let mut pending = alloc::vec![root];
        while let Some(slot) = pending.pop() {
            select_axis(
                &self.nodes[&slot],
                slot,
                axis,
                &mut pending,
                &mut result,
            );
        }
        result
    }

    fn actual_weight(
        &self,
        allocation: &Allocation,
        slot: Slot,
    ) -> Result<geometry::Weight, Error> {
        let node = &self.nodes[&slot];
        Ok(geometry::Weight {
            node: node.resource.ok_or(Error::Invalid)?,
            share: extent(&allocation.areas[&node.first], node.axis),
            total: extent(&allocation.areas[&slot], node.axis) - 1,
        })
    }

    pub fn resize(
        &mut self,
        size: &window::Size,
        request: &geometry::Resize,
        width: Option<u64>,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let mut result = Vec::new();
        for (axis, delta) in [(1, request.cols), (2, request.rows)] {
            result.extend(self.resize_axis(
                size,
                request.window,
                axis,
                delta,
                width.filter(|_| axis == 1),
            )?);
        }
        Ok(result)
    }

    fn resize_axis(
        &mut self,
        size: &window::Size,
        window: Rd,
        axis: u8,
        delta: i64,
        visible: Option<u64>,
    ) -> Result<Vec<geometry::Weight>, Error> {
        if delta == 0 {
            return Ok(Vec::new());
        }
        let allocation = self.allocate(size)?;
        let area = &allocation.areas[&self.leaf(window)?];
        let current = visible.unwrap_or_else(|| extent(area, axis));
        let desired = (i128::from(current) + i128::from(delta))
            .clamp(1, i128::from(dimension(size, axis)));
        let desired = u64::try_from(desired).map_err(|_| Error::Invalid)?;
        let weights = self.fit(size, window, axis, desired)?;
        for weight in &weights {
            let node = self
                .nodes
                .get_mut(&Slot::Resource(weight.node))
                .ok_or(Error::Gone)?;
            node.share = weight.share;
            node.total = weight.total;
        }
        Ok(weights)
    }

    fn apply(&mut self, weights: &[geometry::Weight]) -> Result<(), Error> {
        for weight in weights {
            let node = self
                .nodes
                .get_mut(&Slot::Resource(weight.node))
                .ok_or(Error::Gone)?;
            node.share = weight.share;
            node.total = weight.total;
        }
        Ok(())
    }

    pub fn leaf(&self, window: Rd) -> Result<Slot, Error> {
        self.order
            .iter()
            .copied()
            .find(|rd| {
                self.nodes[rd].axis == 0 && self.nodes[rd].window == window
            })
            .ok_or(Error::Gone)
    }

    fn parent(&self, child: Slot) -> Option<Slot> {
        self.order.iter().copied().find(|rd| {
            let node = &self.nodes[rd];
            node.axis != 0 && (node.first == child || node.second == child)
        })
    }

    fn demands(
        &self,
        before: &Allocation,
        leaf: Slot,
        axis: u8,
        desired: u64,
    ) -> Result<(BTreeMap<Slot, u64>, Vec<Slot>), Error> {
        let mut needs = BTreeMap::new();
        let mut branches = Vec::new();
        let mut child = leaf;
        let mut demand = desired.max(1);
        while let Some(parent) = self.parent(child) {
            needs.insert(child, demand);
            demand = self.parent_demand(before, parent, child, axis, demand)?;
            add_axis(&self.nodes[&parent], parent, axis, &mut branches);
            child = parent;
        }
        Ok((needs, branches))
    }

    fn parent_demand(
        &self,
        before: &Allocation,
        parent: Slot,
        child: Slot,
        axis: u8,
        demand: u64,
    ) -> Result<u64, Error> {
        let node = &self.nodes[&parent];
        if node.axis != axis {
            return Ok(demand);
        }
        let sibling =
            if node.first == child { node.second } else { node.first };
        let minimum = self.minimum(sibling, axis)?;
        let required = demand
            .checked_add(minimum)
            .and_then(|n| n.checked_add(1))
            .ok_or(Error::NoSpace)?;
        Ok(required.max(extent(&before.areas[&parent], axis)))
    }

    fn allocation(
        &self,
        size: &window::Size,
        sizing: &Sizing<'_>,
    ) -> Result<Allocation, Error> {
        if size.cols < self.minimum(self.root, 1)?
            || size.rows < self.minimum(self.root, 2)?
        {
            return Err(Error::Busy);
        }
        let mut areas = BTreeMap::new();
        areas.insert(
            self.root,
            geometry::Rect {
                window: NONE,
                row: 0,
                col: 0,
                rows: size.rows,
                cols: size.cols,
            },
        );
        let mut windows = Vec::new();
        for rd in &self.order {
            self.allocate_node(*rd, sizing, &mut areas, &mut windows)?;
        }
        Ok(Allocation { areas, windows })
    }

    fn allocate_node(
        &self,
        rd: Slot,
        sizing: &Sizing<'_>,
        areas: &mut BTreeMap<Slot, geometry::Rect>,
        windows: &mut Vec<geometry::Rect>,
    ) -> Result<(), Error> {
        let node = &self.nodes[&rd];
        let mut area = areas.get(&rd).cloned().ok_or(Error::Invalid)?;
        if node.axis == 0 {
            area.window = node.window;
            areas.insert(rd, area.clone());
            windows.push(area);
            return Ok(());
        }
        let first = self.first_extent(rd, node, &area, sizing)?;
        let (first, second) = divided(area, node.axis, first);
        areas.insert(node.first, first);
        areas.insert(node.second, second);
        Ok(())
    }

    fn first_extent(
        &self,
        rd: Slot,
        node: &Node,
        area: &geometry::Rect,
        sizing: &Sizing<'_>,
    ) -> Result<u64, Error> {
        let available = extent(area, node.axis) - 1;
        let first = match sizing {
            Sizing::Equal(selected, path) if selected.contains(&rd) => {
                self.equal_first(node, available, path)
            }
            Sizing::Fractions | Sizing::Equal(_, _) => {
                fraction(available, node.share, node.total)?
            }
            Sizing::Requested(axis, needs) => {
                requested_first(node, *axis, needs, available)?
            }
        };
        Ok(first.clamp(
            self.minimum(node.first, node.axis)?,
            available - self.minimum(node.second, node.axis)?,
        ))
    }

    fn equal_first(
        &self,
        node: &Node,
        available: u64,
        path: &BTreeSet<Slot>,
    ) -> u64 {
        let first = units_axis(self.units[&node.first], node.axis);
        let second = units_axis(self.units[&node.second], node.axis);
        let count = first + second;
        let content = available + 1 - (count - 1);
        let remainder = content % count;
        let extra = if path.contains(&node.second) {
            remainder.saturating_sub(1).min(first)
        } else {
            remainder.min(first)
        };
        (content / count) * first + extra + first - 1
    }

    fn minimum(&self, rd: Slot, axis: u8) -> Result<u64, Error> {
        units_axis(*self.units.get(&rd).ok_or(Error::Gone)?, axis)
            .checked_mul(2)
            .and_then(|n| n.checked_sub(1))
            .ok_or(Error::NoSpace)
    }

    fn weights(
        &self,
        allocation: &Allocation,
        branches: impl IntoIterator<Item = Slot>,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let mut result = Vec::new();
        for rd in branches {
            append_weight(self, allocation, rd, &mut result)?;
        }
        Ok(result)
    }
}

fn append_weight(
    tree: &Tree,
    allocation: &Allocation,
    rd: Slot,
    result: &mut Vec<geometry::Weight>,
) -> Result<(), Error> {
    let node = tree.nodes.get(&rd).ok_or(Error::Gone)?;
    if node.axis == 0 {
        return Ok(());
    }
    let share = extent(&allocation.areas[&node.first], node.axis);
    let total = extent(&allocation.areas[&rd], node.axis) - 1;
    if u128::from(share) * u128::from(node.total)
        != u128::from(total) * u128::from(node.share)
    {
        let resource = node.resource.ok_or(Error::Invalid)?;
        result.push(geometry::Weight { node: resource, share, total });
    }
    Ok(())
}

fn add_axis(node: &Node, rd: Slot, axis: u8, branches: &mut Vec<Slot>) {
    if node.axis == axis {
        branches.push(rd);
    }
}

fn requested_first(
    node: &Node,
    axis: u8,
    needs: &BTreeMap<Slot, u64>,
    available: u64,
) -> Result<u64, Error> {
    if node.axis != axis {
        return fraction(available, node.share, node.total);
    }
    if let Some(first) = needs.get(&node.first) {
        return Ok(*first);
    }
    if let Some(second) = needs.get(&node.second) {
        return Ok(available.saturating_sub(*second));
    }
    fraction(available, node.share, node.total)
}

fn node_units(
    node: &Node,
    units: &BTreeMap<Slot, (u64, u64)>,
) -> Result<(u64, u64), Error> {
    if node.axis == 0 {
        return Ok((1, 1));
    }
    let first = units.get(&node.first).ok_or(Error::Invalid)?;
    let second = units.get(&node.second).ok_or(Error::Invalid)?;
    match node.axis {
        1 => Ok((
            first.0.checked_add(second.0).ok_or(Error::NoSpace)?,
            first.1.max(second.1),
        )),
        2 => Ok((
            first.0.max(second.0),
            first.1.checked_add(second.1).ok_or(Error::NoSpace)?,
        )),
        _ => Err(Error::Invalid),
    }
}

fn divided(
    mut first: geometry::Rect,
    axis: u8,
    size: u64,
) -> (geometry::Rect, geometry::Rect) {
    let mut second = first.clone();
    if axis == 1 {
        first.cols = size;
        second.col += size + 1;
        second.cols -= size + 1;
    } else {
        first.rows = size;
        second.row += size + 1;
        second.rows -= size + 1;
    }
    (first, second)
}

pub(super) const fn extent(rect: &geometry::Rect, axis: u8) -> u64 {
    if axis == 1 { rect.cols } else { rect.rows }
}

const fn dimension(size: &window::Size, axis: u8) -> u64 {
    if axis == 1 { size.cols } else { size.rows }
}

const fn units_axis(units: (u64, u64), axis: u8) -> u64 {
    if axis == 1 { units.0 } else { units.1 }
}

fn fraction(cells: u64, share: u64, total: u64) -> Result<u64, Error> {
    if share == 0 || share >= total {
        return Err(Error::Invalid);
    }
    let result =
        (u128::from(cells) * u128::from(share)).div_ceil(u128::from(total));
    u64::try_from(result).map_err(|_| Error::NoSpace)
}

fn merged(
    first: Vec<geometry::Weight>,
    second: Vec<geometry::Weight>,
) -> Vec<geometry::Weight> {
    first
        .into_iter()
        .chain(second)
        .map(|weight| (weight.node, weight))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

fn select_axis(
    node: &Node,
    slot: Slot,
    axis: u8,
    pending: &mut Vec<Slot>,
    selected: &mut BTreeSet<Slot>,
) {
    if node.axis == 0 {
        return;
    }
    if node.axis == axis {
        selected.insert(slot);
    }
    pending.extend([node.second, node.first]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(window: u64) -> windows::Node {
        windows::Node {
            revision: 0,
            axis: 0,
            window: Rd(window),
            first: NONE,
            second: NONE,
            share: 0,
            total: 0,
        }
    }

    fn branch(
        axis: u8,
        first: u64,
        second: u64,
        share: u64,
        total: u64,
    ) -> windows::Node {
        windows::Node {
            revision: 0,
            axis,
            window: NONE,
            first: Rd(first),
            second: Rd(second),
            share,
            total,
        }
    }

    fn three(axis: u8) -> Tree {
        Tree::new(
            Rd(10),
            BTreeMap::from([
                (Rd(10), branch(axis, 11, 20, 39, 79)),
                (Rd(11), leaf(101)),
                (Rd(20), branch(axis, 21, 22, 19, 39)),
                (Rd(21), leaf(102)),
                (Rd(22), leaf(103)),
            ]),
            [10, 11, 20, 21, 22].map(Rd).to_vec(),
        )
        .unwrap()
    }

    fn size() -> window::Size {
        window::Size { cols: 80, rows: 22 }
    }

    fn widths(tree: &Tree, size: &window::Size) -> Vec<(Rd, u64)> {
        tree.allocate(size)
            .unwrap()
            .windows
            .into_iter()
            .map(|rect| (rect.window, rect.cols))
            .collect()
    }

    #[test]
    fn equalize_accounts_for_separators_and_focused_remainders() {
        let mut tree = three(1);
        let weights = tree.equalize(&size(), Rd(103)).unwrap();
        tree.apply(&weights).unwrap();
        assert_eq!(
            widths(&tree, &size()),
            [(Rd(101), 26), (Rd(102), 26), (Rd(103), 26)]
        );
        let size = window::Size { cols: 82, rows: 22 };
        let weights = tree.equalize(&size, Rd(102)).unwrap();
        tree.apply(&weights).unwrap();
        assert_eq!(
            widths(&tree, &size),
            [(Rd(101), 27), (Rd(102), 27), (Rd(103), 26)]
        );
        let weights = tree.equalize(&size, Rd(103)).unwrap();
        tree.apply(&weights).unwrap();
        assert_eq!(
            widths(&tree, &size),
            [(Rd(101), 27), (Rd(102), 26), (Rd(103), 27)]
        );
    }

    #[test]
    fn maximum_fit_changes_both_ancestors_and_keeps_other_minima() {
        let mut tree = three(1);
        assert_eq!(
            widths(&tree, &size()),
            [(Rd(101), 39), (Rd(102), 19), (Rd(103), 20)]
        );
        let weights = tree.fit(&size(), Rd(103), 1, 0).unwrap();
        tree.apply(&weights).unwrap();
        assert_eq!(
            widths(&tree, &size()),
            [(Rd(101), 1), (Rd(102), 1), (Rd(103), 76)]
        );
        let weights = tree.fit(&size(), Rd(103), 1, u64::MAX).unwrap();
        tree.apply(&weights).unwrap();
        assert_eq!(
            widths(&tree, &size()),
            [(Rd(101), 1), (Rd(102), 1), (Rd(103), 76)]
        );
    }

    #[test]
    fn resize_uses_the_nearer_sibling_before_outer_windows() {
        let mut tree = three(1);
        let request = geometry::Resize {
            tree: geometry::Tree {
                root: Rd(10),
                revision: 0,
                zoom: NONE,
                size: size(),
            },
            window: Rd(103),
            cols: 2,
            rows: 0,
            after: NONE,
        };
        tree.resize(&size(), &request, None).unwrap();
        assert_eq!(
            widths(&tree, &size()),
            [(Rd(101), 39), (Rd(102), 17), (Rd(103), 22)]
        );
    }

    fn split_request(axis: u8, before: bool, count: u64) -> geometry::Split {
        geometry::Split {
            tree: geometry::Tree {
                root: Rd(10),
                revision: 0,
                zoom: NONE,
                size: size(),
            },
            window: Rd(101),
            axis,
            before,
            size: count,
            after: NONE,
        }
    }

    #[test]
    fn a_new_after_pane_gets_the_odd_cell_without_fabricated_ids() {
        let mut tree = Tree::new(
            Rd(10),
            BTreeMap::from([(Rd(10), leaf(101))]),
            alloc::vec![Rd(10)],
        )
        .unwrap();
        let request = split_request(1, false, 0);
        let weights = tree.split(&size(), &request).unwrap();
        tree.divide_leaf(Slot::Resource(Rd(10)), &request, 80).unwrap();
        tree.apply(&weights).unwrap();
        let layout = tree.allocate(&size()).unwrap();
        assert_eq!(layout.areas[&Slot::Original].cols, 39);
        assert_eq!(layout.areas[&Slot::Added].cols, 40);
        assert_eq!(weights[0].node, Rd(10));
    }

    fn rows() -> Tree {
        Tree::new(
            Rd(10),
            BTreeMap::from([
                (Rd(10), branch(2, 11, 12, 11, 21)),
                (Rd(11), leaf(101)),
                (Rd(12), leaf(102)),
            ]),
            alloc::vec![Rd(10), Rd(11), Rd(12)],
        )
        .unwrap()
    }

    #[test]
    fn default_split_rebalances_but_counted_split_keeps_other_rows() {
        for (count, expected) in [(0, (7, 7, 6)), (2, (2, 8, 10))] {
            let mut tree = rows();
            let request = split_request(2, true, count);
            let weights = tree.split(&size(), &request).unwrap();
            tree.divide_leaf(Slot::Resource(Rd(11)), &request, 11).unwrap();
            tree.apply(&weights).unwrap();
            let allocated = tree.allocate(&size()).unwrap();
            assert_eq!(
                (
                    allocated.areas[&Slot::Added].rows,
                    allocated.areas[&Slot::Original].rows,
                    allocated.areas[&Slot::Resource(Rd(12))].rows
                ),
                expected
            );
        }
    }
    #[test]
    fn equalize_mixed_axes_keeps_spanning_panes_and_cell_remainders() {
        let mut tree = Tree::new(
            Rd(1),
            BTreeMap::from([
                (Rd(1), branch(1, 2, 9, 1, 2)),
                (Rd(2), branch(2, 3, 8, 1, 2)),
                (Rd(3), branch(1, 4, 5, 1, 2)),
                (Rd(4), leaf(101)),
                (Rd(5), branch(2, 6, 7, 1, 2)),
                (Rd(6), leaf(102)),
                (Rd(7), leaf(103)),
                (Rd(8), leaf(104)),
                (Rd(9), leaf(105)),
            ]),
            [1, 2, 3, 4, 5, 6, 7, 8, 9].map(Rd).to_vec(),
        )
        .unwrap();
        let weights = tree.equalize(&size(), Rd(102)).unwrap();
        tree.apply(&weights).unwrap();
        let allocated = tree.allocate(&size()).unwrap();
        let dimensions: Vec<_> = allocated
            .windows
            .into_iter()
            .map(|rect| (rect.window, rect.col, rect.row, rect.cols, rect.rows))
            .collect();
        assert_eq!(
            dimensions,
            [
                (Rd(101), 0, 0, 26, 15),
                (Rd(102), 27, 0, 26, 7),
                (Rd(103), 27, 8, 26, 7),
                (Rd(104), 0, 16, 53, 6),
                (Rd(105), 54, 0, 26, 22),
            ]
        );
    }
}
