//! A Buffer keeps the source version that supplied its published bytes.

use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{
    ops,
    store::{admission, version},
};
use reovim_text_api::write_guard;

use crate::{Text, files};
use reovim_fs_api::{entry, installed};

#[derive(Default, PartialEq)]
pub struct Stamp {
    pub(super) file: Option<entry::Identity>,
    version: Option<u64>,
}

pub fn capture(ctx: &dyn Calls, source: Rd) -> Result<Stamp, Error> {
    let file = files::identity(ctx, source)?;
    Stamp::capture(ctx, source, file)
}

impl Stamp {
    pub(super) fn capture(
        ctx: &dyn Calls,
        source: Rd,
        file: Option<entry::Identity>,
    ) -> Result<Self, Error> {
        Ok(Self { file, version: version(ctx, source)? })
    }
}

pub fn version(mut ctx: &dyn Calls, source: Rd) -> Result<Option<u64>, Error> {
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

pub fn written(mut ctx: &dyn Calls, held: Handle) -> Result<Stamp, Error> {
    let file = match installed::Call(&mut ctx, held).identity() {
        Ok(id) => Some(id),
        Err(Error::Unsupported) => None,
        Err(error) => return Err(error),
    };
    let version = match version::Call(&mut ctx, held).capture() {
        Ok(version) => Some(version),
        Err(Error::Unsupported) => None,
        Err(error) => return Err(error),
    };
    Ok(Stamp { file, version })
}

impl Text {
    pub(super) fn remember(&self, rd: Rd, source: Rd, stamp: Stamp) {
        let mut state = self.state.borrow_mut();
        if stamp.file.is_some() || stamp.version.is_some() {
            state.versions.insert(rd, (source, stamp));
        } else {
            state.versions.remove(&rd);
        }
    }

    /// The version of the file that supplied the Buffer.
    fn supplied(&self, rd: Rd) -> Option<u64> {
        let state = self.state.borrow();
        state.versions.get(&rd).and_then(|(_, stamp)| stamp.version)
    }

    /// A forced write, over the version that supplied the Buffer or the one
    /// `told` of. The store compares it again right before it installs.
    fn write_over(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        (expected, told): (u64, u64),
        partial: Option<alloc::vec::Vec<u8>>,
    ) -> Result<Rd, Error> {
        self.saving_idle(ctx, rd)?;
        let check = self.admission(ctx, rd)?;
        let changed = check.is_some_and(|check| check.changed);
        let over = if changed {
            let source = self.state.borrow().versions[&rd].0;
            version(ctx, source)?.filter(|now| *now == told)
        } else {
            self.supplied(rd)
        };
        if changed && over.is_none() {
            return Ok(Rd::NONE);
        }
        self.start_saving(ctx, rd, expected, (None, over), partial)
    }

    pub(super) fn admission(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<Option<admission::State>, Error> {
        let Some((source, version)) = self
            .state
            .borrow()
            .versions
            .get(&rd)
            .and_then(|(source, stamp)| Some((*source, stamp.version?)))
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
        // A save that has ended wrote the version the file has now. It
        // is taken in first, or it looks like another program's.
        self.saving_idle(ctx, rd)?;
        match self.admission(ctx, rd)? {
            Some(check) if check.read_only => {
                self.read_only_job(ctx, rd, expected)
            }
            Some(check) if check.changed => Ok(Rd::NONE),
            _ => {
                let to = (None, self.supplied(rd));
                self.start_saving(ctx, rd, expected, to, None)
            }
        }
    }

    fn write_partial(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: write_guard::Partial,
    ) -> Result<Rd, Error> {
        self.write_over(ctx, rd, (0, request.told), Some(request.bytes))
    }

    fn start_over(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: write_guard::Over,
    ) -> Result<Rd, Error> {
        self.write_over(ctx, rd, (request.expected, request.told), None)
    }
}
