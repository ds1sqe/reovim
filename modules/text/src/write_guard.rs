//! A Buffer keeps the source version that supplied its published bytes.

use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{
    ops,
    store::{admission, version},
};
use reovim_text_api::write_guard;

use crate::Text;

pub fn capture(mut ctx: &dyn Calls, source: Rd) -> Result<Option<u64>, Error> {
    if !ops::info(ctx, source)?.apis.contains(&version::hash()) {
        return Ok(None);
    }
    let h = ctx.open(source, Rights::READ)?;
    let got = version::Call(&mut ctx, h).capture();
    let closed = ops::close(ctx, h);
    let got = got?;
    closed?;
    Ok(Some(got))
}

pub fn written(
    mut ctx: &dyn Calls,
    held: Handle,
) -> Result<Option<u64>, Error> {
    match version::Call(&mut ctx, held).capture() {
        Ok(version) => Ok(Some(version)),
        Err(Error::Unsupported) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Text {
    pub(super) fn remember(&self, rd: Rd, source: Rd, version: Option<u64>) {
        if let Some(version) = version {
            self.state.borrow_mut().versions.insert(rd, (source, version));
        }
    }

    fn admission(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<Option<admission::State>, Error> {
        let Some((source, version)) =
            self.state.borrow().versions.get(&rd).copied()
        else {
            return Ok(None);
        };
        let h = ctx.open(source, Rights::READ)?;
        let check = match admission::Call(&mut ctx, h).check(version) {
            Err(Error::Unsupported) => version::Call(&mut ctx, h)
                .changed(version)
                .map(|changed| admission::State { changed, read_only: false }),
            answer => answer,
        };
        let closed = ops::close(ctx, h);
        let check = check?;
        closed?;
        Ok(Some(check))
    }
}

impl write_guard::Api for Text {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        match self.admission(ctx, rd)? {
            Some(check) if check.read_only => {
                self.read_only_job(ctx, rd, expected)
            }
            Some(check) if check.changed => Ok(Rd::NONE),
            _ => self.start_saving(ctx, rd, expected, None, None),
        }
    }

    fn write_partial(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: alloc::vec::Vec<u8>,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, 0, None, Some(bytes))
    }
}
