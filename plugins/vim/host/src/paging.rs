//! Generic fixed-row presentation windows; no codec-specific coordinates.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Rd};
use reovim_plugin_vim::{Effect, PageWant, Paging};
use reovim_sdk::ops;
use reovim_text_api::pages;

use crate::Editor;

const WINDOW_BYTES: u64 = 8 << 20;

struct Loaded {
    shape: pages::Shape,
    geometry: Paging,
    bytes: Vec<u8>,
    want: PageWant,
}

fn read(
    mut ctx: &dyn Calls,
    h: Handle,
    height: usize,
    want: &PageWant,
) -> Result<Loaded, Error> {
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    if shape.stride == 0
        || shape.generation == 0
        || shape.rows.checked_mul(u64::from(shape.stride)) != Some(shape.length)
    {
        return Err(Error::Invalid);
    }
    let total = usize::try_from(shape.rows).map_err(|_| Error::NoSpace)?;
    let line = want.line.min(total.saturating_sub(1));
    let top = want.top.min(line);
    let stride = usize::try_from(shape.stride).map_err(|_| Error::NoSpace)?;
    let maximum = usize::try_from(WINDOW_BYTES / u64::from(shape.stride))
        .map_err(|_| Error::NoSpace)?;
    if height.min(total) > maximum {
        return Err(Error::NoSpace);
    }
    let count = height.saturating_add(128).max(256).min(maximum).min(total);
    let first = top.saturating_sub(64).min(total.saturating_sub(count));
    let mut bytes = Vec::new();
    let mut next = first;
    while next < first + count {
        let count = (first + count - next).min(256).min(65_536 / stride);
        if count == 0 {
            return Err(Error::NoSpace);
        }
        let page = pages::Page {
            expected: shape.generation,
            first: next as u64,
            count: u32::try_from(count).map_err(|_| Error::NoSpace)?,
        };
        let window = pages::Call(&mut ctx, h).read(page)?;
        if window.first != next as u64
            || window.generation != shape.generation
            || window.text.len() != count * stride
        {
            return Err(Error::Stale);
        }
        bytes.extend_from_slice(window.text.as_bytes());
        next += count;
    }
    if pages::Call(&mut ctx, h).snapshot()? != shape {
        return Err(Error::Stale);
    }
    Ok(Loaded {
        shape,
        geometry: Paging { first, rows: total, stride },
        bytes,
        want: PageWant { line, want: want.want, top },
    })
}

pub fn initial(
    ctx: &dyn Calls,
    rd: Rd,
    h: Handle,
    height: usize,
) -> Result<Vec<u8>, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&pages::hash()) {
        return ops::whole(ctx, h);
    }
    read(ctx, h, height, &PageWant { line: 0, want: 0, top: 0 })
        .map(|loaded| loaded.bytes)
}

impl Editor {
    /// One key's effect. The keys behind a command that a paged view does
    /// not have are for the place it did not come to.
    pub(super) fn performed_paged(
        &self,
        ctx: &dyn Calls,
        effect: Effect,
    ) -> Result<(), Error> {
        self.performed(ctx, effect)?;
        self.drop_behind_lacking(ctx)
    }

    pub(super) fn drop_behind_lacking(
        &self,
        ctx: &dyn Calls,
    ) -> Result<(), Error> {
        let refused = self.vim.borrow_mut().lacked_command();
        if refused { self.drop_typed(ctx) } else { Ok(()) }
    }

    pub(super) fn page_read(
        &self,
        ctx: &dyn Calls,
        want: &PageWant,
    ) -> Result<(), Error> {
        self.sync(ctx)?;
        let height = self.stay()?.surface.region()?.size(ctx)?.rows;
        let loaded = read(ctx, self.handle()?, crate::count(height), want)?;
        self.vim.borrow_mut().loaded_page(
            loaded.geometry,
            &loaded.bytes,
            &loaded.want,
        )
    }

    pub(super) fn page_start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        if !ops::info(ctx, rd)?.apis.contains(&pages::hash()) {
            return Ok(());
        }
        let want = PageWant { line: 0, want: 0, top: 0 };
        self.page_read(ctx, &want)
    }

    pub(super) fn page_reload(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if !self.vim.borrow().is_paged() {
            return Ok(false);
        }
        let want = self.vim.borrow().page_wanted();
        let height = self.stay()?.surface.region()?.size(ctx)?.rows;
        let loaded = read(ctx, self.handle()?, crate::count(height), &want)?;
        self.vim.borrow_mut().loaded_page(
            loaded.geometry,
            &loaded.bytes,
            &loaded.want,
        )?;
        Ok(true)
    }

    pub(super) fn page_resize(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let want = self.vim.borrow().page_needed();
        if let Some(want) = want {
            self.page_read(ctx, &want)?;
        }
        Ok(())
    }
}

pub struct FocusPage {
    draft: Rd,
    shape: pages::Shape,
    pub page: reovim_plugin_vim::PreparedPage,
}

impl FocusPage {
    pub fn validate(
        &self,
        mut ctx: &dyn Calls,
        draft: Rd,
        h: Handle,
    ) -> Result<(), Error> {
        if draft != self.draft
            || pages::Call(&mut ctx, h).snapshot()? != self.shape
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
}

pub fn prepare_focus(
    ctx: &dyn Calls,
    draft: Rd,
    h: Handle,
    height: usize,
    want: &PageWant,
) -> Result<FocusPage, Error> {
    let loaded = read(ctx, h, height, want)?;
    if loaded.want != *want {
        return Err(Error::Stale);
    }
    Ok(FocusPage {
        draft,
        shape: loaded.shape,
        page: loaded.geometry.prepare(&loaded.bytes, loaded.want)?,
    })
}

pub fn prepare_pointer(
    mut ctx: &dyn Calls,
    draft: Rd,
    h: Handle,
    height: usize,
    position: &reovim_client_api::chrome::rows::Position,
) -> Result<FocusPage, Error> {
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    if shape.stride == 0 {
        return Err(Error::Invalid);
    }
    let stride = u64::from(shape.stride);
    let want = PageWant {
        line: usize::try_from(position.cursor / stride)
            .map_err(|_| Error::NoSpace)?,
        want: usize::try_from(position.want).map_err(|_| Error::NoSpace)?,
        top: usize::try_from(position.top / stride)
            .map_err(|_| Error::NoSpace)?,
    };
    let prepared = prepare_focus(ctx, draft, h, height, &want)?;
    if prepared.shape != shape {
        return Err(Error::Stale);
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::rc::Rc;
    use alloc::string::String;
    use core::cell::Cell;
    use reovim_kernel_interface::{
        Driver, DriverId, Flags, Hash, Module, Reply, Rights,
    };
    use reovim_rig::Rig;
    use reovim_sdk::{cell, walk::ROOT};

    struct Source(Cell<u64>);
    impl Module for Source {
        fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
            let rd = ctx.register(DriverId(0), home, Some("page"))?;
            ctx.report(rd, Flags::READ, &[pages::decl()])
        }
    }
    impl Driver for Source {
        fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
            Reply::ok(rd.0)
        }
        fn call(
            &self,
            ctx: &dyn Calls,
            h: u64,
            _: Hash,
            method: u16,
            bytes: &[u8],
        ) -> Reply<Vec<u8>> {
            pages::dispatch(self, ctx, Rd(h), method, bytes).into()
        }
    }
    impl pages::Api for Source {
        fn snapshot(
            &self,
            _: &dyn Calls,
            _: Rd,
        ) -> Result<pages::Shape, Error> {
            Ok(pages::Shape {
                generation: self.0.get(),
                length: 4,
                rows: 1,
                stride: 4,
            })
        }
        fn read(
            &self,
            _: &dyn Calls,
            _: Rd,
            page: pages::Page,
        ) -> Result<pages::Window, Error> {
            (page.expected == self.0.get())
                .then_some(pages::Window {
                    generation: self.0.get(),
                    first: page.first,
                    text: String::from("abc\n"),
                })
                .ok_or(Error::Stale)
        }
    }

    #[test]
    fn prepared_focus_refuses_changed_generation_and_resource() {
        let rig = Rig::new("focus-page-fence");
        let host = rig.utilities();
        let source = Rc::new(Source(Cell::new(1)));
        host.load("page-test", source.clone(), alloc::vec![source.clone()])
            .unwrap();
        let ctx = host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/page-test/page").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let want = PageWant { line: 0, want: 0, top: 0 };
        let prepared = prepare_focus(&ctx, rd, h, 1, &want).unwrap();
        assert_eq!(prepared.validate(&ctx, rd, h), Ok(()));
        assert_eq!(prepared.validate(&ctx, Rd(rd.0 + 1), h), Err(Error::Stale));
        source.0.set(2);
        assert_eq!(prepared.validate(&ctx, rd, h), Err(Error::Stale));
        ops::close(&ctx, h).unwrap();
    }
}
