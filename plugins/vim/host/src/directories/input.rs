//! Directory actions use the provider’s entry identities in the current view.

use crate::{Editor, Input, Key, Mode, NONE};
use alloc::{format, string::String, vec::Vec};
use reovim_client_api::directory;
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_plugin_vim::Pos;
use reovim_sdk::ops;

impl Editor {
    pub(crate) fn before_directory_key(
        &self,
        ctx: &dyn Calls,
        stay: &crate::Stay,
    ) -> Option<(Rd, Error)> {
        let dir = self.current_directory()?;
        self.refresh_listing(ctx, stay, None).err().map(|error| (dir, error))
    }

    pub(crate) fn report_refresh(&self, draft: Rd, dir: Rd, error: Error) {
        if self.vim.borrow().notice().2.is_empty()
            && self.stay().is_ok_and(|stay| stay.draft == draft)
            && self.current_directory() == Some(dir)
        {
            self.listing_error(dir, format!("list directory: {error:?}"));
        }
    }

    fn listing_source(&self) -> Option<Rd> {
        self.active_listing(|s| s.source)
    }

    pub(crate) fn directory_input(&self, input: &Input) -> Option<Key> {
        let key = Key::of(input.press.key)?;
        if !matches!(key, Key::Enter | Key::Char('-' | 'a')) {
            return None;
        }
        let vim = self.vim.borrow();
        if vim.mode() != Mode::Normal
            || !vim.showcmd().is_empty()
            || !vim.binding_state().0.is_empty()
            || self.listing_source().is_none()
        {
            return None;
        }
        Some(key)
    }

    pub(crate) fn directory_action(
        &self,
        ctx: &dyn Calls,
        key: Key,
    ) -> Result<(), Error> {
        let source = self.listing_source().ok_or(Error::Gone)?;
        if key == Key::Char('a') {
            return self.directory_prompt(ctx, source);
        }
        let row = self.vim.borrow().position().0 as u64;
        let target = self.listing_call(ctx, |c| match key {
            Key::Enter => c.entry(directory::Row { source, row }),
            _ => c.parent(source),
        })?;
        if target == NONE {
            return Ok(());
        }
        if ops::info(ctx, target)?.flags.contains(Flags::CONTAINER) {
            return self.open_directory(ctx, target, false).map(drop);
        }
        self.shown(ctx, target, "", false, "", "").map(drop)
    }

    fn directory_prompt(
        &self,
        mut ctx: &dyn Calls,
        source: Rd,
    ) -> Result<(), Error> {
        use reovim_client_api::chrome::minibuffer;
        let service =
            crate::cell::resolve(ctx, crate::ROOT, "/self/minibuffer/line")?;
        let h = ctx.open(service, Rights::WRITE)?;
        let result = minibuffer::Call(&mut ctx, h).open(minibuffer::Open {
            owner: self.stay()?.cells.prompt,
            prompt: "Create: ".into(),
            history: "explorer-create".into(),
            text: String::new(),
        });
        ops::close(ctx, h)?;
        result?;
        self.directories.creating.set(Some(source));
        Ok(())
    }

    pub(crate) fn directory_created(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        name: String,
    ) -> Result<(), Error> {
        if name.is_empty() {
            return Ok(());
        }
        let created = self.listing_call(ctx, |c| {
            c.create(directory::Create { source, name })
        });
        match created {
            Ok(rd) => self.refresh_directory(ctx, Some(rd)),
            Err(error) => {
                self.fails(&format!("Explorer create: {error:?}"));
                Ok(())
            }
        }
    }

    pub(crate) fn refresh_directory(
        &self,
        ctx: &dyn Calls,
        select: Option<Rd>,
    ) -> Result<(), Error> {
        if self.listing_source().is_none() {
            return Ok(());
        }
        self.refresh_listing(ctx, self.stay()?.as_ref(), select)
    }

    pub(crate) fn check_listing(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Option<String>, Error> {
        if self.directories.visible.borrow().is_empty() {
            return Ok(None);
        }
        let tab = self.windows_call(ctx, super::read_current)?.tab;
        let shown = self.tab_listing(tab, |s| (s.window, s.directory));
        let Some((window, dir)) = shown else { return Ok(None) };
        let stay =
            self.stays.borrow().get(&window).cloned().ok_or(Error::Gone)?;
        Ok(self.refresh_listing(ctx, &stay, None).err().map(|error| {
            let name = crate::named(ctx, dir).unwrap_or_else(|_| "/".into());
            let reason = match error {
                Error::Gone => "directory gone",
                Error::Denied => "permission denied",
                _ => "cannot read directory",
            };
            let text = format!("{name}: {reason}");
            self.directories.pending_error.replace(Some((dir, text.clone())));
            text
        }))
    }

    fn refresh_listing(
        &self,
        ctx: &dyn Calls,
        stay: &crate::Stay,
        select: Option<Rd>,
    ) -> Result<(), Error> {
        let (dir, source) = {
            let listings = self.directories.visible.borrow();
            let listing = listings.get(&stay.draft).ok_or(Error::Gone)?;
            (listing.directory, listing.source)
        };
        if select.is_none() && !self.listing_call(ctx, |c| c.changed(source))? {
            return Ok(());
        }
        let vim = self.vim.borrow();
        let row = vim.window_position(stay.window)?.0;
        let (anchor, origin) = if self.stay()?.window == stay.window {
            (vim.visual_anchor(), vim.search_origin())
        } else {
            (None, None)
        };
        drop(vim);
        let cursor = self.find_entry(ctx, source, row, select)?;
        let remember = |pos: Pos| {
            self.find_entry(ctx, source, pos.line, None)
                .map(|entry| (entry, pos))
        };
        let anchor = anchor.map(remember).transpose()?;
        let origin = origin.map(remember).transpose()?;
        self.relist_directory(ctx, stay, dir, source, NONE)?;
        let position = |find| {
            self.listing_call(ctx, |c| c.position(find)).map(crate::count)
        };
        let row = position(cursor)?;
        let restore = |(entry, mut pos): (_, Pos)| {
            pos.line = position(entry)?;
            Ok::<_, Error>(pos)
        };
        let anchor = anchor.map(restore).transpose()?;
        let origin = origin.map(restore).transpose()?;
        let bytes = ops::whole(ctx, stay.h)?;
        self.vim.borrow_mut().refresh_rows(
            stay.window,
            &bytes,
            row,
            anchor,
            origin,
        )?;
        self.listing_ready(ctx, dir)
    }

    fn find_entry(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        row: usize,
        select: Option<Rd>,
    ) -> Result<directory::Find, Error> {
        let row = row as u64;
        let entry = match select {
            Some(rd) => rd,
            None => self.listing_call(ctx, |c| {
                c.entry(directory::Row { source, row })
            })?,
        };
        Ok(directory::Find { source, entry, fallback: row })
    }

    pub(crate) fn directory_paths(
        &self,
        ctx: &dyn Calls,
        range: Option<(usize, usize)>,
    ) -> Result<Option<String>, Error> {
        let Some(source) = self.listing_source() else { return Ok(None) };
        let row = self.vim.borrow().position().0;
        let (first, last) = range.unwrap_or((row, row));
        let entries = self.listing_call(ctx, |c| {
            (first..=last)
                .map(|row| c.entry(directory::Row { source, row: row as u64 }))
                .collect::<Result<Vec<_>, Error>>()
        })?;
        let root = ops::where_is(ctx, self.root.get().unwrap_or(crate::ROOT))?;
        let paths = entries
            .into_iter()
            .filter(|rd| *rd != NONE)
            .map(|rd| self.entry_path(ctx, &root, rd))
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(Some(paths.join("\n")))
    }

    fn entry_path(
        &self,
        ctx: &dyn Calls,
        root: &str,
        rd: Rd,
    ) -> Result<String, Error> {
        let tree = ops::where_is(ctx, rd)?;
        let mut path = match tree.strip_prefix(root) {
            Some("") => "/".into(),
            Some(name) if name.starts_with('/') => {
                reovim_client_api::reference::path(
                    name,
                    self.home_directory.borrow().as_deref(),
                )
            }
            _ => tree,
        };
        if ops::info(ctx, rd)?.flags.contains(Flags::CONTAINER)
            && !path.ends_with('/')
        {
            path.push('/');
        }
        Ok(path)
    }
}
