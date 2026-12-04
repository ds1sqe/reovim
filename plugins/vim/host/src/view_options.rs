//! Read-only view options; set and init retain mutation ownership.

use crate::{DRIVER, Editor};
use alloc::collections::BTreeMap;
use reovim_client_api::chrome::view_options::{self, Values};
use reovim_kernel_interface::{Calls, Error, Flags, Kind, Rd};
use reovim_plugin_vim::options::{OPTIONS, OptionSpec};

impl Editor {
    pub(super) fn publish_options(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.publish_window_options(ctx, self.stay()?.as_ref())
    }

    pub(super) fn publish_window_options(
        &self,
        ctx: &dyn Calls,
        stay: &crate::Stay,
    ) -> Result<(), Error> {
        let mut changed = false;
        for (rd, _) in
            stay.cells.options.iter().filter(|(_, s)| !s.client_owned())
        {
            changed |= self.publish_fact(ctx, stay, *rd)?;
        }
        if changed {
            ctx.changed(stay.cells.options_root, Kind::Modify)?;
        }
        Ok(())
    }
}

impl view_options::Api for Editor {
    fn snapshot(&self, _: &dyn Calls, rd: Rd) -> Result<Values, Error> {
        let window = self
            .stays
            .borrow()
            .values()
            .find(|stay| stay.cells.options_root == rd)
            .map(|stay| stay.window)
            .or_else(|| self.stay().ok().map(|stay| stay.window))
            .ok_or(Error::Closed)?;
        Ok(self.vim.borrow().window_options(window)?.clone())
    }
}

pub fn registered(
    ctx: &dyn Calls,
    home: Rd,
) -> Result<(Rd, BTreeMap<Rd, &'static OptionSpec>), Error> {
    let root = ctx.register(DRIVER, home, Some("options"))?;
    ctx.report(
        root,
        Flags::READ.union(Flags::CONTAINER),
        &[view_options::decl()],
    )?;
    let mut cells = BTreeMap::new();
    for spec in OPTIONS {
        let rd = ctx.register(DRIVER, root, Some(spec.name))?;
        ctx.report(rd, Flags::READ, &[])?;
        cells.insert(rd, spec);
    }
    Ok((root, cells))
}
