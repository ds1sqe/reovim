//! Declared source views; a normal owned handle releases the mounted draft.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_client_api::{NONE, buffers, draft, outside};
use reovim_kernel_interface::{
    Calls, DriverId, Error, Flags, Handle, Rd, Rights,
};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use reovim_text_api::{history, publish, source_view, text};

use crate::refused::KEPT;
use crate::{Editor, drafted};

// Zero is the REPL owner; normal local Resource cookies carry the local bit.
pub const LEASE: u64 = 1;

pub struct Mounted {
    original: Rd,
    buffer: Rd,
    source: Rd,
    view: Rd,
    drafts: Vec<(Rd, Rd)>,
    transferring: bool,
    /// A save of `original` landed that the view does not know of.
    landed: bool,
}

fn presentable(ctx: &dyn Calls, view: Rd) -> Result<(), Error> {
    let info = ops::info(ctx, view)?;
    if info.flags.contains(Flags::READ) && !info.flags.contains(Flags::WRITE) {
        return Ok(());
    }
    let apis = info.apis;
    [text::hash(), history::hash(), publish::hash()]
        .iter()
        .all(|api| apis.contains(api))
        .then_some(())
        .ok_or(Error::Unsupported)
}

/// The text below a view, read again. Where nobody typed in either one,
/// what it takes is another Client's. Edits that were not sent stay: the
/// text is behind, and reading it would drop them without a word.
fn refreshed(
    ctx: &dyn Calls,
    original: Rd,
    views: &[(Rd, Rd)],
) -> Result<(), Error> {
    if crate::theirs::unsent(ctx, original, original) {
        return Ok(());
    }
    let mut own = crate::peers::own_edits(ctx, original)?;
    for (draft, _) in views {
        own |= crate::peers::own_edits(ctx, *draft)?;
    }
    let h = ctx.open(original, Rights::READ | Rights::WRITE)?;
    let mut calls = ctx;
    let mut call = draft::Call(&mut calls, h);
    let result = if own { call.reload() } else { call.adopt() };
    let _ = ops::close(ctx, h);
    result
}

/// Whether nothing that was typed into `draft` is still on its way.
pub fn all_sent(ctx: &dyn Calls, draft: Rd) -> Result<bool, Error> {
    let h = ctx.open(draft, Rights::READ)?;
    let status = draft::Call(&mut &*ctx, h).status();
    let _ = ops::close(ctx, h);
    let status = status?;
    Ok(!status.pending && !status.uncertain && status.error.is_empty())
}

fn forgotten(vim: &mut reovim_plugin_vim::Vim, mounted: &Mounted) {
    if mounted.drafts.iter().any(|(draft, _)| Some(*draft) == vim.buffer()) {
        vim.leave();
    }
    for (draft, view) in &mounted.drafts {
        vim.retired(*draft, *view);
    }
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
        if !self.stored(ctx)? {
            return Ok(KEPT.into());
        }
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
        let draft =
            presentable(ctx, view).and_then(|()| drafted(ctx, Some(view)));
        let _ = ops::close(ctx, lease);
        let draft = draft?;
        if crate::peers::own_edits(ctx, draft)?
            && !crate::peers::own_edits(ctx, original)?
        {
            let h = ctx.open(draft, Rights::READ | Rights::WRITE)?;
            let result = draft::Call(&mut calls, h).adopt();
            let _ = ops::close(ctx, h);
            result?;
        }
        self.mounted.replace(Some(Mounted {
            original,
            buffer: over,
            source,
            view,
            drafts: alloc::vec![(draft, view)],
            transferring: false,
            landed: false,
        }));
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
        if !self.stored(ctx)? {
            return Ok(KEPT.into());
        }
        let (original, source, views) = self
            .mounted
            .borrow()
            .as_ref()
            .map(|m| (m.original, m.source, m.drafts.clone()))
            .ok_or(Error::Invalid)?;
        refreshed(ctx, original, &views)?;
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
    ) -> Result<Option<Handle>, Error> {
        let pointer = ops::lookup(ctx, buffer, "over")?;
        let over: Rd = decode(&ops::bytes(ctx, pointer)?)?;
        if !self.mount_contains(ctx, over)? {
            return Ok(None);
        }
        self.mount_draft(buffer, over);
        let rd = ctx.register(DriverId(0), home, Some("mounted"))?;
        ctx.report(rd, Flags::READ, &[])?;
        self.mount_retaining.set(Some(rd));
        let held = ctx.open(rd, Rights::READ);
        self.mount_retaining.set(None);
        held.map(Some)
    }

    pub(super) fn mount_contains(
        &self,
        ctx: &dyn Calls,
        target: Rd,
    ) -> Result<bool, Error> {
        let Some(root) = self.mounted.borrow().as_ref().map(|m| m.view) else {
            return Ok(false);
        };
        contains(ctx, root, target)
    }

    pub(super) fn mount_transfer(&self) {
        let Some(mounted) = &mut *self.mounted.borrow_mut() else { return };
        mounted.transferring = mounted
            .drafts
            .iter()
            .any(|(draft, _)| Some(*draft) == self.vim.borrow().buffer());
    }

    fn mount_transferred(&self) -> bool {
        let mut state = self.mounted.borrow_mut();
        let Some(mounted) = state.as_mut() else { return false };
        core::mem::take(&mut mounted.transferring)
    }

    fn mount_draft(&self, buffer: Rd, over: Rd) {
        let Some(mounted) = &mut *self.mounted.borrow_mut() else { return };
        mounted.transferring = false;
        if !mounted.drafts.iter().any(|(draft, _)| *draft == buffer) {
            mounted.drafts.push((buffer, over));
        }
    }

    pub(super) fn mount_cookie(&self, rd: Rd) -> Option<u64> {
        (self.mount_retaining.get() == Some(rd)).then_some(LEASE)
    }

    pub(super) fn mounted_file(
        &self,
        draft: Rd,
    ) -> Option<(Rd, outside::Mount)> {
        let state = self.mounted.borrow();
        let mounted = state.as_ref()?;
        let (_, view) = mounted.drafts.iter().find(|(rd, _)| *rd == draft)?;
        let mount = outside::Mount {
            buffer: mounted.buffer,
            source: mounted.source,
            view: *view,
            draft,
        };
        Some((mounted.original, mount))
    }

    /// The Buffer that a mounted view changes beside the draft `original`.
    pub(super) fn buffer_of(&self, original: Rd) -> Option<Rd> {
        let state = self.mounted.borrow();
        state.as_ref().filter(|m| m.original == original).map(|m| m.buffer)
    }

    pub(super) fn view_of(&self, original: Rd) -> Option<Rd> {
        let state = self.mounted.borrow();
        let mount = state.as_ref().filter(|m| m.original == original)?;
        mount.drafts.first().map(|(draft, _)| *draft)
    }

    /// The bytes of `file` are saved. The view that shows them now can
    /// be another one than the save began in.
    pub(super) fn view_landed(&self, file: Option<Rd>) {
        if let Some(mounted) = &mut *self.mounted.borrow_mut()
            && Some(mounted.original) == file
        {
            mounted.landed = true;
        }
    }

    /// Let the view read which of its changes are saved. That reads all
    /// of it again, so it waits until everything typed there is sent.
    pub(super) fn view_saved(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let landed = |m: &&Mounted| m.landed;
        let file =
            self.mounted.borrow().as_ref().filter(landed).map(|m| m.original);
        let Some(view) = file.and_then(|file| self.view_of(file)) else {
            return Ok(());
        };
        if !self.between_edits(ctx)? {
            return Ok(());
        }
        let sent = all_sent(ctx, view);
        if sent == Ok(false) {
            return Ok(());
        }
        if let Some(mounted) = &mut *self.mounted.borrow_mut() {
            mounted.landed = false;
        }
        let shown = self.vim.borrow().buffer() == Some(view);
        let read = match sent {
            Err(error) => Err(error),
            Ok(_) if shown => self.reload(ctx, true),
            Ok(_) => refreshed(ctx, view, &[]),
        };
        let Err(error) = read else { return Ok(()) };
        self.fails(&format!("Saved, but the view was not read: {error:?}"));
        self.publish_message(ctx)
    }

    /// How many views of `buffer` are open here.
    pub(super) fn mounted_views(&self, buffer: Rd) -> usize {
        let state = self.mounted.borrow();
        let mounted = state.as_ref().filter(|m| m.buffer == buffer);
        mounted.map_or(0, |mounted| mounted.drafts.len())
    }

    fn mount_shown(&self) -> bool {
        let state = self.mounted.borrow();
        let Some(mounted) = state.as_ref() else { return false };
        self.stays.borrow().values().any(|stay| {
            mounted.drafts.iter().any(|(draft, _)| *draft == stay.draft)
        })
    }

    pub(super) fn mount_closed(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.mount_shown() || self.mount_transferred() {
            return Ok(());
        }
        let Some(mounted) = self.mounted.borrow_mut().take() else {
            return Ok(());
        };
        let restored = if self.returning.get() == Some(mounted.original) {
            Ok(())
        } else {
            refreshed(ctx, mounted.original, &mounted.drafts)
        };
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let h = ctx.open(list, Rights::WRITE)?;
        let mut calls = ctx;
        let mut result = Ok(());
        for (draft, _) in mounted.drafts.iter().rev() {
            self.save_goes_on(*draft, mounted.original);
            let closed = buffers::Call(&mut calls, h).close(*draft);
            // One that is behind is closed too, and answers `Stale`.
            let closed = crate::closed_draft(closed);
            result = result.and(closed);
        }
        let _ = ops::close(ctx, h);
        forgotten(&mut self.vim.borrow_mut(), &mounted);
        restored.and(result)
    }
}

fn contains(ctx: &dyn Calls, root: Rd, mut target: Rd) -> Result<bool, Error> {
    for _ in 0..64 {
        if target == root {
            return Ok(true);
        }
        if target == ROOT || target == NONE {
            return Ok(false);
        }
        target = ops::parent(ctx, target)?;
    }
    Err(Error::NoSpace)
}
