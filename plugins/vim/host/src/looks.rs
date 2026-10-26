//! Yank presentation belongs to its originating window and Buffer generation.

use alloc::{collections::BTreeMap, vec::Vec};
use core::cell::RefCell;
use reovim_client_api::{draft, looks, origin};
use reovim_kernel_interface::{Calls, Error, Flags, Kind, Rd, Rights};
use reovim_sdk::{cell, decode, ops, sgr, walk::ROOT};

use crate::{DRIVER, Editor};

#[derive(Default)]
pub struct Looks {
    nodes: BTreeMap<Rd, Rd>,
    flash: Option<Flash>,
}

impl Looks {
    pub fn clear_flash(&mut self) {
        self.flash = None;
    }
}

struct Flash {
    window: Rd,
    over: Rd,
    generation: u64,
    until: u64,
    segments: Vec<(usize, usize)>,
}

impl Editor {
    pub(super) fn looks_started(&self, ctx: &dyn Calls) -> Result<(), Error> {
        self.looks_for(ctx, self.stay()?.draft)
    }

    pub(super) fn looks_for(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        if self.repl_buffer(draft) {
            return Ok(());
        }
        if self.looks.borrow().nodes.contains_key(&draft) {
            return Ok(());
        }
        self.prune_looks(ctx)?;
        let home = self.home.get().ok_or(Error::Closed)?;
        let number = ops::info(ctx, draft)?.name.ok_or(Error::Invalid)?;
        let parent = ctx.register(DRIVER, home, Some(&number))?;
        ctx.report(parent, Flags::CONTAINER, &[])?;
        let node = ctx.register(DRIVER, parent, Some("looks"))?;
        ctx.report(node, Flags::READ, &[looks::decl()])?;
        self.looks.borrow_mut().nodes.insert(draft, node);
        Ok(())
    }

    fn prune_looks(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let old: Vec<_> = self.looks.borrow().nodes.keys().copied().collect();
        for draft in old {
            prune_node(ctx, &self.looks, draft)?;
        }
        Ok(())
    }

    pub(super) fn yank_flash(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let mut vim = self.vim.borrow_mut();
        let Some(segments) = vim.take_yank() else { return Ok(()) };
        let macro_input = vim.taken().is_some_and(|i| i.origin == origin::FED);
        drop(vim);
        if macro_input {
            return Ok(());
        }
        self.looks_started(ctx)?;
        let stay = self.stay()?;
        let clock = cell::resolve(ctx, ROOT, "/self/dev/clock")?;
        let now: u64 = decode(&ops::bytes(ctx, clock)?)?;
        let generation = draft::Call(&mut &*ctx, stay.h).generation()?;
        self.looks.borrow_mut().flash = Some(Flash {
            window: stay.window,
            over: stay.draft,
            generation,
            until: now.saturating_add(150_000_000),
            segments,
        });
        if let Some(node) = self.looks.borrow().nodes.get(&stay.draft) {
            ctx.changed(*node, Kind::Modify)?;
        }
        Ok(())
    }

    pub(super) fn flash_runs(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: &looks::Range,
    ) -> Result<Option<Vec<looks::Look>>, Error> {
        let over = self
            .looks
            .borrow()
            .nodes
            .iter()
            .find(|(_, node)| **node == rd)
            .map(|(over, _)| *over);
        let Some(over) = over else { return Ok(None) };
        self.flash_items(ctx, over, range).map(Some)
    }

    pub(super) fn flash_items(
        &self,
        ctx: &dyn Calls,
        over: Rd,
        range: &looks::Range,
    ) -> Result<Vec<looks::Look>, Error> {
        let held = self.looks.borrow();
        let Some(flash) = held
            .flash
            .as_ref()
            .filter(|flash| flash.over == over && flash.window == range.window)
        else {
            return Ok(Vec::new());
        };
        if self
            .stays
            .borrow()
            .get(&flash.window)
            .is_none_or(|stay| stay.draft != over)
            || generation(ctx, over)? != flash.generation
        {
            return Ok(Vec::new());
        }
        Ok(flash
            .segments
            .iter()
            .filter_map(|&(from, to)| {
                (from < to
                    && (from as u64) < range.to
                    && (to as u64) > range.from)
                    .then_some(looks::Look {
                        from: from as u64,
                        to: to as u64,
                        style: sgr::INCSEARCH,
                        priority: 200,
                        until: flash.until,
                    })
            })
            .collect())
    }

    pub(super) fn ordinary_looks(&self, rd: Rd) -> bool {
        self.looks.borrow().nodes.values().any(|node| *node == rd)
    }
}

fn generation(ctx: &dyn Calls, over: Rd) -> Result<u64, Error> {
    let h = ctx.open(over, Rights::READ)?;
    let result = draft::Call(&mut &*ctx, h).generation();
    ops::close(ctx, h)?;
    result
}

fn prune_node(
    ctx: &dyn Calls,
    looks: &RefCell<Looks>,
    draft: Rd,
) -> Result<(), Error> {
    match ops::info(ctx, draft) {
        Ok(_) => Ok(()),
        Err(Error::Gone | Error::Closed | Error::Invalid) => {
            let node =
                looks.borrow_mut().nodes.remove(&draft).ok_or(Error::Gone)?;
            ctx.unregister(ops::parent(ctx, node)?)
        }
        Err(error) => Err(error),
    }
}
