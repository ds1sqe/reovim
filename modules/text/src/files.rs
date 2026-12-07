//! A loaded file can be opened under any of its current names.

use crate::{Calls, Error, Node, Rd, Rights, Text, Vec};
use reovim_fs_api::entry;
use reovim_sdk::ops;

pub fn loaded_file(
    text: &Text,
    ctx: &dyn Calls,
    source: Rd,
) -> Result<Option<Rd>, Error> {
    let state = text.state.borrow();
    let loaded: Vec<_> = state
        .holders
        .keys()
        .filter_map(|&rd| match state.nodes.get(&rd)? {
            Node::Buffer { source: Some(file), .. } => Some((rd, *file)),
            _ => None,
        })
        .collect();
    drop(state);
    if loaded.is_empty() {
        return Ok(None);
    }
    let Some(target) = identity(ctx, source)? else { return Ok(None) };
    for (rd, file) in loaded {
        if identity(ctx, file)?.as_ref() == Some(&target) {
            return Ok(Some(rd));
        }
    }
    Ok(None)
}

fn identity(
    mut ctx: &dyn Calls,
    rd: Rd,
) -> Result<Option<entry::Identity>, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&entry::hash()) {
        return Ok(None);
    }
    let h = ctx.open(rd, Rights::READ)?;
    let answer = entry::Call(&mut ctx, h).inspect();
    ops::close(ctx, h)?;
    match answer {
        Ok(entry::Entry::File(id)) => Ok(Some(id)),
        Ok(entry::Entry::Directory(_) | entry::Entry::Special)
        | Err(Error::Gone) => Ok(None),
        Err(error) => Err(error),
    }
}
