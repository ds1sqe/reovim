//! `tree`, a Driver under `/bin`: its declaration and its
//! run. The slots it is served through are the crate's.
//!
//! One run answers with an output cell holding the target and what is
//! under it, Containers first and then cells, each by name, ending
//! with the count of what was drawn. `L` stops the walk that many
//! levels down and 0 does not stop it; an empty target is the `cwd`
//! the run was given, whose path the first line then says.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use reovim_kernel_interface::{Calls, Error, Flags, Rd};
use reovim_sdk::{cell, ops};

use crate::Coreutils;
use crate::format::{self, Entry};

reovim_sdk::declare! {
    use crate::values::values::Tree;
    api tree ver 1 {
        0 run(args: Args) -> Rd: READ;
        1 value(request: Request) -> Tree: READ;
        2 show(request: Show) -> utf8(1_048_576): READ;
    }
    record Request { surface: utf8(256), args: Input }
    record Input { target: utf8(256), L: u64 }
    record Show { surface: utf8(256), args: Tree }
    record Args { L: u64, cwd: Rd, color: bool, target: utf8(256) }
}

/// What a run takes, beside the api it belongs to.
pub use tree::Args;
pub(crate) use tree::{decl, dispatch};

impl tree::Api for Coreutils {
    fn value(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: tree::Request,
    ) -> Result<crate::values::values::Tree, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        snapshot(
            ctx,
            &Args {
                L: request.args.L,
                cwd: crate::values::cwd(ctx, surface)?,
                color: false,
                target: request.args.target,
            },
        )
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        request: tree::Show,
    ) -> Result<String, Error> {
        let surface = crate::values::surface(ctx, &request.surface)?;
        shown(&request.args, crate::values::color(ctx, surface)?)
    }

    fn run(&self, ctx: &dyn Calls, rd: Rd, args: Args) -> Result<Rd, Error> {
        let text = text(ctx, &args)?;
        self.cell(ctx, rd, text.into_bytes())
    }
}

/// The target on its own line, what is under it, and the counts.
fn text(ctx: &dyn Calls, args: &Args) -> Result<String, Error> {
    shown(&snapshot(ctx, args)?, args.color)
}

fn snapshot(
    ctx: &dyn Calls,
    args: &Args,
) -> Result<crate::values::values::Tree, Error> {
    let rd = cell::resolve(ctx, args.cwd, &args.target)?;
    let info = ops::info(ctx, rd)?;
    let head = if args.target.is_empty() {
        ops::where_is(ctx, rd)?
    } else {
        args.target.clone()
    };
    let container = info.flags.contains(Flags::CONTAINER);
    let entry = Entry { name: format::named(rd, &info), rd, info };
    let mut nodes = alloc::vec![crate::values::values::Node {
        entry: crate::values::entry(entry, 0),
        parent: 0,
    }];
    if container {
        let kids = ordered(format::entries(ctx, rd)?);
        let depth = match usize::try_from(args.L).unwrap_or(usize::MAX) {
            0 => usize::MAX,
            levels => levels,
        };
        descend(ctx, kids, 0, depth, &mut nodes)?;
    }
    Ok(crate::values::values::Tree { head, nodes })
}

fn descend(
    ctx: &dyn Calls,
    kids: Vec<Entry>,
    parent: u64,
    depth: usize,
    nodes: &mut Vec<crate::values::values::Node>,
) -> Result<(), Error> {
    for kid in kids {
        let container = kid.info.flags.contains(Flags::CONTAINER);
        let children = format::entries(ctx, kid.rd);
        let index = nodes.len() as u64;
        nodes.push(crate::values::values::Node {
            entry: crate::values::entry(kid, 0),
            parent,
        });
        // A disappearing or unlistable child stays in the drawing.
        if let (true, Ok(kids)) = (container && depth > 1, children) {
            descend(ctx, ordered(kids), index, depth - 1, nodes)?;
        }
    }
    Ok(())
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
    let mut text = format!("{}\n", tree.head);
    draw(tree, &children, 0, "", color, &mut text);
    let containers =
        tree.nodes.iter().skip(1).filter(|node| node.entry.container).count();
    let cells =
        tree.nodes.iter().skip(1).filter(|node| !node.entry.container).count();
    let _ = write!(text, "\n{containers} containers, {cells} cells\n");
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
        let entry = crate::values::restored(&tree.nodes[*index].entry);
        let name = format::painted(&entry.name, &entry.info, color);
        let _ = writeln!(out, "{prefix}{stem}{name}");
        draw(tree, children, *index, &format!("{prefix}{below}"), color, out);
    }
}
