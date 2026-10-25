//! The user Buffers shared by the bufferline and buffer picker.

use alloc::string::String;
use reovim_client_api::{NONE, open};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{decode, ops};
use reovim_text_api::history;

/// A user draft and its presentation name; identity is always the draft.
pub struct Entry {
    /// The exact draft, including source-less modified drafts.
    pub draft: Rd,
    /// The source, when this draft has one.
    pub source: Option<Rd>,
    /// Source basename, active intended basename, or `[No Name]`.
    pub name: String,
}

/// Read one entry using the bufferline's eligibility rule. Owned drafts
/// and inactive, unchanged source-less drafts are absent.
///
/// # Errors
/// Resource, metadata or History read failures.
pub fn entry(
    ctx: &dyn Calls,
    draft: Rd,
    active: Rd,
    ask: &open::Ask,
) -> Result<Option<Entry>, Error> {
    if optional(ctx, draft, "owner")?.is_some_and(|owner| owner != NONE) {
        return Ok(None);
    }
    let source = optional(ctx, draft, "source")?;
    if source.is_none() && draft != active && !modified(ctx, draft)? {
        return Ok(None);
    }
    let name = if let Some(source) = source {
        ops::info(ctx, source)?.name.unwrap_or_default()
    } else if draft == active && !ask.name.is_empty() {
        ask.name.rsplit('/').next().unwrap_or("[No Name]").into()
    } else {
        "[No Name]".into()
    };
    Ok(Some(Entry { draft, source, name }))
}

fn optional(
    ctx: &dyn Calls,
    draft: Rd,
    name: &str,
) -> Result<Option<Rd>, Error> {
    match ops::lookup(ctx, draft, name) {
        Ok(rd) => decode(&ops::bytes(ctx, rd)?).map(Some),
        Err(Error::Invalid) => Ok(None),
        Err(error) => Err(error),
    }
}

fn modified(mut ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    if !ops::info(ctx, draft)?.apis.contains(&history::hash()) {
        return Ok(false);
    }
    let h = ctx.open(draft, Rights::READ)?;
    let tree = history::Call(&mut ctx, h).tree();
    ops::close(ctx, h)?;
    let tree = tree?;
    Ok(tree.head != tree.published)
}
