//! The Plugins that draw over a text.

use alloc::vec::Vec;

use reovim_client::SELF;
use reovim_client_api::looks;
use reovim_kernel_interface::{Calls, Error, Handle, Rd};
use reovim_sdk::ops;

/// Every `looks` Driver over `rd`, each opened READ: the child named
/// as `rd` is under a Plugin's home, offering that api.
///
/// The Kernel checked the declaration when the Driver reported it and
/// keeps its hash in the rd's own `Info`, so one `Op::Info` — the read
/// `stat` makes — is the whole test, and a name that offers no `looks`
/// is passed over. So is one that will not open: a decoration the tui
/// cannot read is a decoration that is not there. The second answer
/// says that a Plugin does not know yet whether it has one.
pub fn looks_of(
    ctx: &dyn Calls,
    rd: Rd,
) -> Result<(Vec<(Rd, Handle)>, bool), Error> {
    let mut found = Vec::new();
    let mut waits = false;
    let Some(name) = ops::info(ctx, rd)?.name else {
        return Ok((found, waits));
    };
    for home in ops::children(ctx, SELF)? {
        let node = serving(ctx, home, &name);
        waits |= node == Err(Error::Busy);
        let Ok(Some(node)) = node else { continue };
        let Ok(h) = ops::watch(ctx, node) else { continue };
        found.push((node, h));
    }
    Ok((found, waits))
}

/// The `looks` node the Plugin at `home` serves over the rd named
/// `name`, where it serves one.
pub fn serving(
    ctx: &dyn Calls,
    home: Rd,
    name: &str,
) -> Result<Option<Rd>, Error> {
    let over = ops::lookup(ctx, home, name)?;
    let node = ops::lookup(ctx, over, "looks")?;
    let offers = ops::info(ctx, node)?.apis;
    Ok(offers.contains(&looks::hash()).then_some(node))
}
