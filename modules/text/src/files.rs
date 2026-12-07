//! A Buffer may be opened under another name of the file it loaded.

use crate::{Calls, Error, Rd, Rights, Text, Vec};
use core::ops::RangeBounds;
use reovim_fs_api::entry;
use reovim_sdk::ops;

impl Text {
    pub(super) fn loaded_file(
        &self,
        ctx: &dyn Calls,
        buffers: impl RangeBounds<Rd>,
        target: &entry::Identity,
    ) -> Option<Rd> {
        let matches = self.state.borrow().file_candidates(buffers, target);
        matches.into_iter().find_map(|(rd, source)| {
            let live = identity(ctx, source).ok().flatten();
            (live.as_ref() == Some(target)).then_some(rd)
        })
    }
}

impl crate::State {
    fn file_candidates(
        &self,
        buffers: impl RangeBounds<Rd>,
        target: &entry::Identity,
    ) -> Vec<(Rd, Rd)> {
        self.holders
            .range(buffers)
            .filter_map(|(&rd, _)| {
                let (source, stamp) = self.versions.get(&rd)?;
                (stamp.file.as_ref() == Some(target)).then_some((rd, *source))
            })
            .collect()
    }
}

impl reovim_text_api::file::Api for Text {
    fn holds(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: entry::Identity,
    ) -> Result<bool, Error> {
        Ok(self.loaded_file(ctx, rd..=rd, &target).is_some())
    }
}

pub fn identity(
    mut ctx: &dyn Calls,
    rd: Rd,
) -> Result<Option<entry::Identity>, Error> {
    if !ops::info(ctx, rd)?.apis.contains(&entry::hash()) {
        return Ok(None);
    }
    let h = ctx.open(rd, Rights::READ)?;
    let answer = entry::Call(&mut ctx, h).inspect();
    ops::close(ctx, h)?;
    match answer {
        Ok(entry::Entry::File(id)) => Ok(Some(id)),
        Ok(entry::Entry::Directory(_) | entry::Entry::Special)
        | Err(Error::Gone) => Ok(None),
        Err(error) => Err(error),
    }
}
