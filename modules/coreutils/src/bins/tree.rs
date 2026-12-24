//! Capture a resource tree and render its hierarchy, depth and kinds.
//!
//! Paths resolve from the surface; evaluation casts remain plain data.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use reovim_kernel_interface::{Calls, Error, Flags, Rd};
use reovim_sdk::ops;

use crate::Coreutils;
use crate::format::{self, Entry};

reovim_sdk::declare! {
    use crate::values::values::Tree;
    api tree ver 2 {
        1 value(request: Request) -> Tree: READ;
        2 show(request: Show) -> utf8(1_048_576): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256), L: u64 }
    record Show { surface: utf8(256), presentation: bool, args: Tree }
}

pub(crate) use tree::{decl, dispatch};

impl tree::Api for Coreutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: tree::Request,
    ) -> Result<crate::values::values::Tree, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        let cwd = crate::values::cwd(ctx, surface)?;
        snapshot(ctx, cwd, &request.args)
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: tree::Show,
    ) -> Result<String, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        shown(
            &request.args,
            request.presentation && crate::values::color(ctx, surface)?,
        )
    }
}

fn snapshot(
    ctx: &dyn Calls,
    cwd: Rd,
    args: &tree::Input,
) -> Result<crate::values::values::Tree, Error> {
    let rd = crate::values::target(ctx, cwd, &args.target)?;
    let info = ops::info(ctx, rd)?;
    let head = if args.target.is_empty() {
        ops::where_is(ctx, rd)?
    } else {
        args.target.clone()
    };
    let entry = Entry { name: format::named(rd, &info), rd, info };
    let mut walk = Walk {
        nodes: alloc::vec![crate::values::values::Node {
            entry: crate::values::entry(entry, 0),
            parent: 0,
            refused: String::new(),
        }],
        levels: alloc::vec![0],
        most: if args.L == 0 { UNASKED } else { MOST },
        stopped: 0,
    };
    let depth = if args.L == 0 { u64::MAX } else { args.L };
    let mut at = 0;
    while at < walk.nodes.len() && walk.stopped == 0 {
        if walk.levels[at] < depth && walk.nodes[at].entry.container {
            walk.descend(ctx, at)?;
        }
        at += 1;
    }
    let Walk { nodes, stopped, .. } = walk;
    Ok(crate::values::values::Tree { head, nodes, stopped })
}

/// Most entries under the target of a walk that was given no depth.
const UNASKED: usize = 2000;
/// Most entries under the target of any walk: with it, what one value
/// holds.
const MOST: usize = 4095;

/// A walk level by level, so that one which stops early has shown every
/// level above the one it stopped in.
struct Walk {
    nodes: Vec<crate::values::values::Node>,
    /// How deep each node is.
    levels: Vec<u64>,
    most: usize,
    /// The deepest level shown whole, at least 1, once the walk stopped.
    stopped: u64,
}

impl Walk {
    /// The children of the node `at`. A directory that refuses stays in
    /// the drawing with its reason; only the target's refusal is the
    /// walk's.
    fn descend(&mut self, ctx: &dyn Calls, at: usize) -> Result<(), Error> {
        let mut children = match ops::children(ctx, Rd(self.nodes[at].entry.rd))
        {
            Ok(children) => children,
            Err(error) if at == 0 => return Err(error),
            Err(error) => {
                self.nodes[at].refused = format!("{error:?}");
                return Ok(());
            }
        };
        let room = (self.most + 1).saturating_sub(self.nodes.len());
        if children.len() > room {
            children.truncate(room);
            self.stopped = self.levels[at].max(1);
        }
        for kid in ordered(format::listed(ctx, children)) {
            self.nodes.push(crate::values::values::Node {
                entry: crate::values::entry(kid, 0),
                parent: at as u64,
                refused: String::new(),
            });
            self.levels.push(self.levels[at] + 1);
        }
        Ok(())
    }
}

fn shown(
    tree: &crate::values::values::Tree,
    color: bool,
) -> Result<String, Error> {
    let mut children = alloc::vec![Vec::new(); tree.nodes.len()];
    for (index, node) in tree.nodes.iter().enumerate().skip(1) {
        let parent =
            usize::try_from(node.parent).map_err(|_| Error::Invalid)?;
        if parent >= index {
            return Err(Error::Invalid);
        }
        children[parent].push(index);
    }
    let mut text = format!("{}\n", format::shown(&tree.head, color));
    draw(tree, &children, 0, "", color, &mut text);
    let containers =
        tree.nodes.iter().skip(1).filter(|node| node.entry.container).count();
    let cells =
        tree.nodes.iter().skip(1).filter(|node| !node.entry.container).count();
    let _ = write!(text, "\n{containers} containers, {cells} cells\n");
    if tree.stopped > 0 {
        let (shown, head) = (tree.nodes.len() - 1, &tree.head);
        let _ = writeln!(
            text,
            "stopped after {shown} entries; give a depth: tree {head:?} {}",
            tree.stopped
        );
    }
    Ok(text)
}

/// Containers first and then cells, each by name, as a drawing wants
/// them.
fn ordered(mut kids: Vec<Entry>) -> Vec<Entry> {
    let cell = |entry: &Entry| !entry.info.flags.contains(Flags::CONTAINER);
    kids.sort_by(|a, b| {
        cell(a).cmp(&cell(b)).then_with(|| a.name.cmp(&b.name))
    });
    kids
}

fn draw(
    tree: &crate::values::values::Tree,
    children: &[Vec<usize>],
    parent: usize,
    prefix: &str,
    color: bool,
    out: &mut String,
) {
    let Some(kids) = children.get(parent) else { return };
    for (position, index) in kids.iter().enumerate() {
        let last = position + 1 == kids.len();
        let stem = if last { "└── " } else { "├── " };
        let below = if last { "    " } else { "│   " };
        let node = &tree.nodes[*index];
        let entry = crate::values::restored(&node.entry);
        let name = format::painted(&entry.name, &entry.info, color);
        let why = if node.refused.is_empty() {
            String::new()
        } else {
            format!(" (cannot be read: {})", node.refused)
        };
        let _ = writeln!(out, "{prefix}{stem}{name}{why}");
        draw(tree, children, *index, &format!("{prefix}{below}"), color, out);
    }
}
