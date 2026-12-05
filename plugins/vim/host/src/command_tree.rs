//! The permanent command directory and its window-local names.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::Cell;
use reovim_kernel_interface::{Calls, Decl, Error, Flags, Rd};
use reovim_plugin_vim::bins::{abbreviated, declared};

use crate::{DRIVER, Editor};

pub struct Commands(Vec<(&'static str, Rc<[Decl; 2]>)>);

impl Default for Commands {
    fn default() -> Self {
        let mut entries: Vec<_> = declared()
            .into_iter()
            .map(|(name, decl)| {
                let mut legacy = decl.clone();
                legacy.methods.retain(|method| method.number == 0);
                (name, Rc::new([legacy, decl]))
            })
            .collect();
        for (short, full) in abbreviated() {
            let (_, decls) = entries
                .iter()
                .find(|(name, _)| *name == full)
                .expect("every abbreviation has a declared full name");
            entries.push((short, Rc::clone(decls)));
        }
        Self(entries)
    }
}

impl Commands {
    pub(super) fn declaration(&self, name: &str) -> Option<&Decl> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, pair)| &pair[1])
    }
}

pub struct Bin {
    pub(super) rd: Rd,
    published: Cell<usize>,
}

impl Bin {
    pub(super) const fn new(rd: Rd) -> Self {
        Self { rd, published: Cell::new(0) }
    }

    pub(super) fn publish(
        &self,
        ctx: &dyn Calls,
        commands: &Commands,
        name: &str,
    ) -> Result<Rd, Error> {
        // Publish in the original order even if lookup precedes enumeration.
        let end = if name.is_empty() {
            commands.0.len()
        } else {
            commands
                .0
                .iter()
                .position(|(n, _)| *n == name)
                .ok_or(Error::Invalid)?
                + 1
        };
        let start = self.published.get();
        if !name.is_empty() && end <= start {
            return reovim_sdk::ops::lookup(ctx, self.rd, name);
        }
        let mut rd = self.rd;
        for (child, decls) in &commands.0[start..end] {
            rd = self.publish_child(ctx, child, decls.as_slice())?;
            self.published.set(self.published.get() + 1);
        }
        Ok(if name.is_empty() { self.rd } else { rd })
    }

    fn publish_child(
        &self,
        ctx: &dyn Calls,
        name: &str,
        decls: &[Decl],
    ) -> Result<Rd, Error> {
        let rd = ctx.register(DRIVER, self.rd, Some(name))?;
        let flags = Flags::READ.union(Flags::CONTAINER);
        if let Err(error) = ctx.report(rd, flags, decls) {
            ctx.unregister(rd)?;
            return Err(error);
        }
        Ok(rd)
    }
}

impl Editor {
    pub(super) fn command_bin(&self) -> Result<Rd, Error> {
        self.legacy.borrow().as_ref().map(|c| c.bin.rd).ok_or(Error::Closed)
    }

    pub(super) fn window_bin_lookup(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        name: &str,
    ) -> Result<Rd, Error> {
        let cells = self
            .stays
            .borrow()
            .values()
            .find(|s| s.cells.bin.rd == rd)
            .map(|s| Rc::clone(&s.cells))
            .ok_or(Error::Unsupported)?;
        cells.bin.publish(ctx, &self.commands, name)
    }
}
