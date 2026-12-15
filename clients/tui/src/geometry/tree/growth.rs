//! Fit the focused tile without taking another tile below its minimum.
use super::{
    Allocation, BTreeMap, Error, Rd, Slot, Tree, Vec, fraction, geometry,
    window,
};

struct Need {
    cells: u64,
    exact: bool,
}

impl Tree {
    pub(in crate::geometry) fn widen(
        &mut self,
        size: &window::Size,
        window: Rd,
        target: u64,
    ) -> Result<bool, Error> {
        let focus = self.leaf(window)?;
        let before = self.allocate(size)?;
        let weights =
            grow_axis(self, &before, focus, 1, size.cols, 40, target)?;
        self.apply(&weights)?;
        Ok(!weights.is_empty())
    }

    pub(super) fn grow(
        &self,
        size: &window::Size,
        window: Rd,
    ) -> Result<Vec<geometry::Weight>, Error> {
        let focus = self.leaf(window)?;
        let before = self.allocate(size)?;
        let mut weights = grow_axis(
            self,
            &before,
            focus,
            1,
            size.cols,
            40,
            preferred(size.cols),
        )?;
        weights.extend(grow_axis(
            self,
            &before,
            focus,
            2,
            size.rows,
            10,
            preferred(size.rows),
        )?);
        Ok(weights)
    }
}

const fn preferred(length: u64) -> u64 {
    (length * 62 + 50) / 100
}

// Only the nearest divider sets the exact size. Other dividers stay
// at their screen positions unless a child needs more room.
fn requirements(
    tree: &Tree,
    focus: Slot,
    axis: u8,
    minimum: u64,
    target: u64,
) -> BTreeMap<Slot, Need> {
    let mut needs = BTreeMap::<Slot, Need>::new();
    for &slot in tree.order.iter().rev() {
        let node = &tree.nodes[&slot];
        let need = if slot == focus {
            Need { cells: target, exact: true }
        } else if node.axis == 0 {
            Need { cells: minimum, exact: false }
        } else if node.axis == axis {
            let cells = needs[&node.first].cells + needs[&node.second].cells;
            Need { cells: cells + 1, exact: false }
        } else {
            let a = &needs[&node.first];
            let b = &needs[&node.second];
            Need { cells: a.cells.max(b.cells), exact: a.exact || b.exact }
        };
        needs.insert(slot, need);
    }
    needs
}

fn grow_axis(
    tree: &Tree,
    before: &Allocation,
    focus: Slot,
    axis: u8,
    length: u64,
    minimum: u64,
    target: u64,
) -> Result<Vec<geometry::Weight>, Error> {
    let needs = requirements(tree, focus, axis, minimum, target);
    if needs[&tree.root].cells > length || needs[&tree.root].exact {
        return Ok(Vec::new());
    }
    let mut spans = BTreeMap::from([(tree.root, (0, length))]);
    let mut weights = Vec::new();
    for &slot in &tree.order {
        let node = &tree.nodes[&slot];
        let (start, span) = spans[&slot];
        if node.axis == 0 {
            continue;
        }
        if node.axis != axis {
            spans.insert(node.first, (start, span));
            spans.insert(node.second, (start, span));
            continue;
        }
        let total = span - 1;
        let current = fraction(total, node.share, node.total)?;
        let first = &needs[&node.first];
        let second = &needs[&node.second];
        let second_area = &before.areas[&node.second];
        let edge = if axis == 1 { second_area.col } else { second_area.row };
        let desired = match (first.exact, second.exact) {
            (true, _) => target,
            (_, true) => total - target,
            _ => edge.saturating_sub(start + 1),
        };
        let share = desired.clamp(first.cells, total - second.cells);
        spans.insert(node.first, (start, share));
        spans.insert(node.second, (start + share + 1, total - share));
        if share != current {
            weights.push(geometry::Weight {
                node: node.resource.ok_or(Error::Invalid)?,
                share,
                total,
            });
        }
    }
    // A parallel subtree sharing this span can need more than the target.
    if spans[&focus].1 != target {
        return Ok(Vec::new());
    }
    Ok(weights)
}
