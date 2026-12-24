//! One enumeration per read handle, without registering every name.

use super::{Fs, Observation, host, map, valid};
use alloc::vec::IntoIter;
use reovim_fs_api::members::{Api, Item, Page};
use reovim_kernel_interface::{Calls, Error, Rd};

pub struct Remaining {
    version: u64,
    entries: IntoIter<reovim_host::Entry>,
}

impl Remaining {
    fn page(&mut self) -> Page {
        let items = self
            .entries
            .by_ref()
            .take(256)
            .map(|entry| Item {
                name: entry.name,
                directory: entry.kind == reovim_host::Kind::Dir,
            })
            .collect();
        Page { version: self.version, items, more: self.entries.len() > 0 }
    }
}

pub struct Reader<'a> {
    pub fs: &'a Fs,
    pub cookie: u64,
}

impl Api for Reader<'_> {
    fn version(&self, ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
        let (path, _) = self.fs.path(rd)?;
        let (now, version) = self.fs.observe(ctx, rd, &path)?;
        if now == Observation::Special {
            return Err(Error::Closed);
        }
        if now != Observation::Missing {
            self.fs.refresh_kind(ctx, rd, &path, now.directory())?;
        }
        now.directory().then_some(version).ok_or(Error::Gone)
    }

    fn first(&self, ctx: &dyn Calls, rd: Rd) -> Result<Page, Error> {
        self.fs.pages.borrow_mut().remove(&self.cookie);
        let (path, _) = self.fs.path(rd)?;
        // A concurrent mutation must invalidate this read on the next key.
        let version = self.version(ctx, rd)?;
        let mut entries = host::list(&path).map_err(map)?;
        entries.retain(|e| valid(&e.name));
        let mut read = Remaining { version, entries: entries.into_iter() };
        let page = read.page();
        if page.more {
            self.fs.pages.borrow_mut().insert(self.cookie, read);
        }
        Ok(page)
    }

    fn more(&self, _: &dyn Calls, _: Rd) -> Result<Page, Error> {
        let mut pages = self.fs.pages.borrow_mut();
        let page = pages.get_mut(&self.cookie).ok_or(Error::Invalid)?.page();
        if !page.more {
            pages.remove(&self.cookie);
        }
        Ok(page)
    }
}
