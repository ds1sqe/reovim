//! Commit displays are bounded immutable sources, opened through client.open.

use super::{Browse, Display, Phase, ready};
use crate::{Git, blame, preview};
use alloc::{format, vec::Vec};
use reovim_client_api::open;
use reovim_git_api::result;
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

const SHOW_BYTES: usize = 65536;

impl Browse {
    pub(super) fn show_step(
        &mut self,
        ctx: &dyn Calls,
        git: &Git,
    ) -> Result<bool, Error> {
        let handle = self.handle()?;
        if !ready(ctx, handle)? {
            return Ok(true);
        }
        let Phase::Show { commit, bytes } = &mut self.phase else {
            return Err(Error::Invalid);
        };
        let page = result::Call(&mut &*ctx, handle)
            .show(result::Bytes { at: bytes.len() as u64, len: 16384 })?;
        if page.total > SHOW_BYTES as u64 {
            return Err(Error::NoSpace);
        }
        if page.at != bytes.len() as u64
            || (page.bytes.is_empty() && page.at < page.total)
        {
            return Err(Error::Invalid);
        }
        bytes.extend(page.bytes);
        if bytes.len() as u64 != page.total {
            return Ok(true);
        }
        let text = preview::display(bytes, SHOW_BYTES * 4)?;
        git.show(ctx, text.into_bytes(), &blame::hash(commit))?;
        Ok(false)
    }
}

impl Git {
    fn show(
        &self,
        ctx: &dyn Calls,
        bytes: Vec<u8>,
        hash: &str,
    ) -> Result<(), Error> {
        if self.displays.borrow().len() >= 8 {
            return Err(Error::NoSpace);
        }
        let home = *self.home.get().ok_or(Error::Gone)?;
        let rd = ctx.register(DriverId(0), home, None)?;
        ctx.report(rd, Flags::READ, &[])?;
        self.displays.borrow_mut().push(Display { rd, bytes, readers: 0 });
        let answer = ask(ctx, rd, hash);
        if answer.is_err() {
            self.displays.borrow_mut().retain(|display| display.rd != rd);
            let _ = ctx.unregister(rd);
        }
        answer
    }

    pub(crate) fn open_display(&self, rd: Rd) {
        if let Some(display) = self
            .displays
            .borrow_mut()
            .iter_mut()
            .find(|display| display.rd == rd)
        {
            display.readers += 1;
        }
    }

    pub(crate) fn close_display(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mut displays = self.displays.borrow_mut();
        let Some(at) = displays.iter().position(|display| display.rd == rd)
        else {
            return Ok(());
        };
        displays[at].readers = displays[at].readers.saturating_sub(1);
        if displays[at].readers == 0 {
            displays.remove(at);
            ctx.unregister(rd)?;
        }
        Ok(())
    }

    pub(crate) fn read_display(
        &self,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Option<Vec<u8>> {
        self.displays.borrow().iter().find(|display| display.rd == rd).map(
            |display| reovim_kernel_interface::part(&display.bytes, at, len),
        )
    }
}

fn ask(ctx: &dyn Calls, target: Rd, hash: &str) -> Result<(), Error> {
    let rd = cell::resolve(ctx, ROOT, "/self/dev/open")?;
    let h = ctx.open(rd, Rights::WRITE)?;
    let answer = open::Call(&mut &*ctx, h).open(open::Ask {
        target,
        plugin: "vim".into(),
        name: format!("git show {hash}"),
        line: 0,
        locator: alloc::string::String::new(),
    });
    let _ = ops::close(ctx, h);
    answer
}
