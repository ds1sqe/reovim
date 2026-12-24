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

fn version(mut ctx: &dyn Calls, source: Rd) -> Result<Option<u64>, Error> {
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

    /// The version a guarded save may write over: the one that supplied
    /// the Buffer, or what another `target` holds now.
    pub(super) fn expected(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Option<Rd>,
    ) -> Result<Option<u64>, Error> {
        if let Some(target) = target {
            return version(ctx, target);
        }
        let state = self.state.borrow();
        Ok(state.versions.get(&rd).and_then(|(_, stamp)| stamp.version))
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
            _ => self.start_saving(ctx, rd, expected, (None, true), None),
        }
    }

    fn write_partial(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: alloc::vec::Vec<u8>,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, 0, (None, false), Some(bytes))
    }
}
