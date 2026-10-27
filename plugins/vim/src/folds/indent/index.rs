//! Source lengths and minimum levels, without shifted suffix byte offsets.

use alloc::{vec, vec::Vec};

#[derive(Clone, Debug, Default)]
pub(super) struct Line {
    pub len: usize,
    pub indent: usize,
    pub raw: Option<u8>,
    pub level: u8,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bytes: usize,
    min: u8,
}

impl Default for Node {
    fn default() -> Self {
        Self { bytes: 0, min: u8::MAX }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::folds) struct Index {
    pub(super) lines: Vec<Line>,
    nodes: Vec<Node>,
    size: usize,
}

impl Index {
    pub fn allocate(&mut self) {
        self.size = self.lines.len().max(1).next_power_of_two();
        self.nodes = vec![Node::default(); self.size * 2];
    }

    pub const fn allocated(&self) -> usize {
        self.size
    }

    pub fn leaf(&mut self, at: usize) {
        let line = &self.lines[at];
        self.nodes[self.size + at] = Node { bytes: line.len, min: line.level };
    }

    pub fn parent(&mut self, at: usize) {
        let a = self.nodes[at * 2];
        let b = self.nodes[at * 2 + 1];
        self.nodes[at] =
            Node { bytes: a.bytes + b.bytes, min: a.min.min(b.min) };
    }

    pub const fn point_start(&self, line: usize) -> usize {
        self.size + line
    }
}

pub(super) fn prefix(index: &Index, line: usize, visits: &mut usize) -> usize {
    if line == index.lines.len() {
        *visits += 1;
        return index.nodes[1].bytes;
    }
    let mut at = index.size + line;
    let mut bytes = 0;
    while at > 1 {
        *visits += 1;
        if at % 2 == 1 {
            bytes += index.nodes[at - 1].bytes;
        }
        at /= 2;
    }
    bytes
}

pub(super) fn line_at(index: &Index, byte: usize, visits: &mut usize) -> usize {
    let mut remaining = byte;
    let mut node = 1;
    while node < index.size {
        *visits += 1;
        node *= 2;
        if remaining >= index.nodes[node].bytes {
            remaining -= index.nodes[node].bytes;
            node += 1;
        }
    }
    (node - index.size).min(index.lines.len().saturating_sub(1))
}

pub(super) fn lower(
    index: &Index,
    line: usize,
    level: u8,
    before: bool,
    visits: &mut usize,
) -> Option<usize> {
    let mut at = index.size + line;
    while at > 1 {
        *visits += 1;
        let sibling = if before && at % 2 == 1 {
            Some(at - 1)
        } else if !before && at.is_multiple_of(2) {
            Some(at + 1)
        } else {
            None
        };
        if let Some(sibling) = sibling.filter(|&n| index.nodes[n].min < level) {
            return Some(descend(index, sibling, level, before, visits));
        }
        at /= 2;
    }
    None
}

fn descend(
    index: &Index,
    mut node: usize,
    level: u8,
    last: bool,
    visits: &mut usize,
) -> usize {
    while node < index.size {
        *visits += 1;
        let preferred = node * 2 + usize::from(last);
        node = if index.nodes[preferred].min < level {
            preferred
        } else {
            node * 2 + usize::from(!last)
        };
    }
    node - index.size
}
