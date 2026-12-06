//! Directory actions use the provider’s entry identities in the current view.

use crate::{Editor, Input, Key, Mode, NONE};
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use reovim_client_api::directory;
use reovim_kernel_interface::{Calls, Error, Flags, Rd, Rights};
use reovim_sdk::ops;

impl Editor {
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
        let Some(source) = self.listing_source() else { return Ok(()) };
        if select.is_none() && !self.listing_call(ctx, |c| c.changed(source))? {
            return Ok(());
        }
        let draft = self.stay()?.draft;
        let dir = self.directories.visible.borrow()[&draft].directory;
        let row = self.vim.borrow().position().0;
        let selected = match select {
            Some(rd) => rd,
            None => self.listing_call(ctx, |c| {
                c.entry(directory::Row { source, row: row as u64 })
            })?,
        };
        self.open_directory(ctx, dir, false)?;
        let source = self.listing_source().ok_or(Error::Gone)?;
        let row = self.listing_call(ctx, |c| {
            c.position(directory::Find {
                source,
                entry: selected,
                fallback: row as u64,
            })
        })?;
        self.vim.borrow_mut().goto(&(row + 1).to_string());
        Ok(())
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
