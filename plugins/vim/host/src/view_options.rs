//! Read-only view options; set and init retain mutation ownership.

use crate::{DRIVER, Editor};
use alloc::collections::BTreeMap;
use reovim_client_api::chrome::view_options::{self, Values};
use reovim_kernel_interface::{Calls, Error, Flags, Kind, Rd};

impl Editor {
    pub(super) fn publish_options(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stay = self.stay()?;
        let mut changed = false;
        for rd in stay.cells.options.keys() {
            changed |= self.publish_fact(ctx, &stay, *rd)?;
        }
        if changed {
            ctx.changed(stay.cells.options_root, Kind::Modify)?;
        }
        Ok(())
    }
}

impl view_options::Api for Editor {
    fn snapshot(&self, _: &dyn Calls, _: Rd) -> Result<Values, Error> {
        Ok(self.vim.borrow().view_options().clone())
    }
}

pub fn registered(
    ctx: &dyn Calls,
    home: Rd,
) -> Result<(Rd, BTreeMap<Rd, &'static str>), Error> {
    let root = ctx.register(DRIVER, home, Some("options"))?;
    ctx.report(
        root,
        Flags::READ.union(Flags::CONTAINER),
        &[view_options::decl()],
    )?;
    let mut cells = BTreeMap::new();
    for name in [
        "ignorecase",
        "smartcase",
        "hlsearch",
        "vi",
        "leader",
        "number",
        "relativenumber",
        "wrap",
        "linebreak",
        "cursorline",
        "colorcolumn",
        "scrolloff",
        "list",
        "listchars",
        "signcolumn",
    ] {
        let rd = ctx.register(DRIVER, root, Some(name))?;
        ctx.report(rd, Flags::READ, &[])?;
        cells.insert(rd, name);
    }
    Ok((root, cells))
}
