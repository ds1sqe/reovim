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
    if !listed(ctx, draft)? {
        return Ok(None);
    }
    let source = optional(ctx, draft, "source")?;
    if source.is_none() && draft != active && !modified(ctx, draft)? {
        return Ok(None);
    }
    let intended = if draft == active { ask.name.as_str() } else { "" };
    let name = if let Some(source) = source {
        source_name(ctx, source, intended)?
    } else if !intended.is_empty() {
        intended.rsplit('/').next().unwrap_or("[No Name]").into()
    } else {
        "[No Name]".into()
    };
    Ok(Some(Entry { draft, source, name }))
}

/// What text over `source` goes by when it was opened as `opened`: the
/// file's name. A listing is a cell of this Client whose name is only a
/// number, so it keeps what it was opened as.
///
/// ```no_run
/// # use reovim_kernel_interface::{Calls, Error, Rd};
/// fn title(ctx: &dyn Calls, source: Rd) -> Result<String, Error> {
///     reovim_client_region::bufferlist::source_name(ctx, source, "src")
/// }
/// ```
///
/// # Errors
/// As `Op::Info`.
pub fn source_name(
    ctx: &dyn Calls,
    source: Rd,
    opened: &str,
) -> Result<String, Error> {
    let number = |name: &String| name.bytes().all(|b| b.is_ascii_digit());
    let name = ops::info(ctx, source)?.name;
    let kept = source >= Rd::OWN && !opened.is_empty();
    let own = name.filter(|name| !(kept && number(name)));
    Ok(own.unwrap_or_else(|| opened.into()))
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

/// Whether a Buffer belongs to the user's list rather than a Plugin.
///
/// ```no_run
/// # use reovim_kernel_interface::{Calls, Error, Rd};
/// fn user(ctx: &dyn Calls, buffer: Rd) -> Result<bool, Error> {
///     reovim_client_region::bufferlist::listed(ctx, buffer)
/// }
/// ```
///
/// # Errors
/// Resource or ownership-cell read failures.
pub fn listed(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    Ok(optional(ctx, draft, "owner")?.is_none_or(|owner| owner == NONE))
}

/// Whether the Buffer's current History differs from its published state.
///
/// ```no_run
/// # use reovim_kernel_interface::{Calls, Error, Rd};
/// fn dirty(ctx: &dyn Calls, buffer: Rd) -> Result<bool, Error> {
///     reovim_client_region::bufferlist::modified(ctx, buffer)
/// }
/// ```
///
/// # Errors
/// Resource metadata or History query failures.
pub fn modified(mut ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    if !ops::info(ctx, draft)?.apis.contains(&history::hash()) {
        return Ok(false);
    }
    let h = ctx.open(draft, Rights::READ)?;
    let current = history::Call(&mut ctx, h).current();
    ops::close(ctx, h)?;
    let current = current?;
    Ok(current.head != current.published)
}
