//! `..` in a name a person typed: the directory the system finds there.
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

use crate::{above, entry};

/// Where `name` leads from `from` after its last `..`, and what is left
/// of it; `up` finds the directory above one, as [`parent`] does. A name
/// with no `..` is handed back as it is and asks nothing.
///
/// ```no_run
/// use reovim_fs_api::climb::{climbed, parent};
/// use reovim_kernel_interface::{Calls, Error, Rd};
/// use reovim_sdk::cell;
/// fn file(ctx: &dyn Calls, from: Rd, name: &str) -> Result<Rd, Error> {
///     let (at, rest) = climbed(ctx, from, name, parent)?;
///     cell::resolve(ctx, at, rest)
/// }
/// ```
///
/// # Errors
/// Those of the lookups and of `up`.
pub fn climbed<'a>(
    ctx: &dyn Calls,
    from: Rd,
    name: &'a str,
    up: impl Fn(&dyn Calls, Rd) -> Result<Rd, Error>,
) -> Result<(Rd, &'a str), Error> {
    let (mut at, mut rest) = (from, name);
    while let Some((before, after)) = cut(rest) {
        at = up(ctx, cell::resolve(ctx, at, before)?)?;
        rest = after.trim_start_matches('/');
    }
    Ok((at, rest))
}

/// `name` around its first `..`.
fn cut(name: &str) -> Option<(&str, &str)> {
    let mut start = 0;
    for part in name.split('/') {
        if part == ".." {
            return Some((&name[..start], &name[start + part.len()..]));
        }
        start += part.len() + 1;
    }
    None
}

/// The directory above `rd`: [`above`] where a filesystem has it, else
/// the parent in the tree. See [`climbed`] for its use.
///
/// # Errors
/// As `above`; `Gone` for a file, which has nothing above it.
pub fn parent(mut ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
    if rd == ROOT {
        return Ok(ROOT);
    }
    let apis = ops::info(ctx, rd)?.apis;
    if !apis.contains(&above::hash()) {
        // A file has nothing above it; what is no file is the tree's.
        let file = apis.contains(&entry::hash());
        return if file { Err(Error::Gone) } else { ops::parent(ctx, rd) };
    }
    let h = ctx.open(rd, Rights::READ)?;
    let found = above::Call(&mut ctx, h).above();
    ops::close(ctx, h)?;
    found
}

/// As [`parent`], and above a filesystem's root the tree goes on: for who
/// walks the whole tree. See [`climbed`] for its use.
///
/// # Errors
/// As [`parent`].
pub fn parent_in_tree(ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
    parent(ctx, rd).or_else(|error| {
        let next = ops::parent(ctx, rd)?;
        let root = !ops::info(ctx, next)?.apis.contains(&above::hash());
        if error == Error::Invalid && root { Ok(next) } else { Err(error) }
    })
}
