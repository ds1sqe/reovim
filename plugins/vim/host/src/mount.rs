//! Declared source views; a normal owned handle releases the mounted draft.

use alloc::format;
use alloc::string::String;

use reovim_client_api::{NONE, buffers, draft};
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd, Rights};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::{history, publish, source_view, text};

use crate::{Editor, drafted};

// Zero is the REPL owner; normal local Resource cookies carry the local bit.
pub const LEASE: u64 = 1;

pub struct Mounted {
    original: Rd,
    source: Rd,
    draft: Rd,
    view: Rd,
}

fn editable(ctx: &dyn Calls, view: Rd) -> Result<(), Error> {
    let apis = ops::info(ctx, view)?.apis;
    [text::hash(), history::hash(), publish::hash()]
        .iter()
        .all(|api| apis.contains(api))
        .then_some(())
        .ok_or(Error::Unsupported)
}

fn refreshed(ctx: &dyn Calls, original: Rd) -> Result<(), Error> {
    let h = ctx.open(original, Rights::READ | Rights::WRITE)?;
    let mut calls = ctx;
    let result = draft::Call(&mut calls, h).reload();
    let _ = ops::close(ctx, h);
    result
}

fn forgotten(vim: &mut reovim_plugin_vim::Vim, mounted: &Mounted) {
    if vim.buffer() == Some(mounted.draft) {
        vim.leave();
    }
    vim.retired(mounted.draft, mounted.view);
}

impl Editor {
    pub(super) fn mount(
        &self,
        ctx: &dyn Calls,
        name: &str,
    ) -> Result<String, Error> {
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '\0'])
        {
            return Err(Error::Invalid);
        }
        if self.mounted.borrow().is_some() {
            return Err(Error::Busy);
        }
        self.sync(ctx)?;
        let original = self.vim.borrow().buffer().ok_or(Error::Closed)?;
        let source = self.vim.borrow().source().unwrap_or(NONE);
        let over = ops::lookup(ctx, original, "over")?;
        let over = decode(&ops::bytes(ctx, over)?)?;
        let opener = cell::resolve(ctx, ROOT, &format!("/module/{name}/open"))?;
        if !ops::info(ctx, opener)?.apis.contains(&source_view::hash()) {
            return Err(Error::Unsupported);
        }
        let mut calls = ctx;
        let h = ctx.open(opener, Rights::WRITE)?;
        let result = source_view::Call(&mut calls, h).open(over);
        let _ = ops::close(ctx, h);
        let view = result?;
        // The Client draft's source handle bridges the upcoming Plugin swap.
        let lease = ctx.open(view, Rights::READ)?;
        let draft = editable(ctx, view).and_then(|()| drafted(ctx, Some(view)));
        let _ = ops::close(ctx, lease);
        let draft = draft?;
        self.mounted.replace(Some(Mounted { original, source, draft, view }));
        let shown =
            self.shown(ctx, view, "vim", true, "", "").inspect_err(|_| {
                let _ = self.mount_closed(ctx);
            })?;
        if !shown {
            self.mount_closed(ctx)?;
        }
        Ok(String::new())
    }

    pub(super) fn umount(&self, ctx: &dyn Calls) -> Result<String, Error> {
        self.sync(ctx)?;
        let (original, source) = self
            .mounted
            .borrow()
            .as_ref()
            .map(|m| (m.original, m.source))
            .ok_or(Error::Invalid)?;
        refreshed(ctx, original)?;
        self.returning.set(Some(original));
        if !self.shown(ctx, source, "vim", true, "", "")? {
            self.returning.set(None);
        }
        Ok(String::new())
    }

    pub(super) fn mount_hold(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        buffer: Rd,
    ) -> Result<(), Error> {
        let active =
            self.mounted.borrow().as_ref().is_some_and(|m| m.draft == buffer);
        if !active {
            return Ok(());
        }
        let rd = ctx.register(DriverId(0), home, Some("mounted"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.mount_retaining.set(Some(rd));
        let held = ctx.open(rd, Rights::READ);
        self.mount_retaining.set(None);
        held.map(|_| ())
    }

    pub(super) fn mount_cookie(&self, rd: Rd) -> Option<u64> {
        (self.mount_retaining.get() == Some(rd)).then_some(LEASE)
    }

    pub(super) fn mount_closed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let Some(mounted) = self.mounted.borrow_mut().take() else {
            return Ok(());
        };
        let restored = if self.returning.get() == Some(mounted.original) {
            Ok(())
        } else {
            refreshed(ctx, mounted.original)
        };
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let h = ctx.open(list, Rights::WRITE)?;
        let mut calls = ctx;
        let result = buffers::Call(&mut calls, h).close(mounted.draft);
        let _ = ops::close(ctx, h);
        forgotten(&mut self.vim.borrow_mut(), &mounted);
        restored.and(result)
    }
}
