//! Completed pages keep their identity and enforce the whole encoded bound.

use alloc::vec::Vec;
use core::cell::Ref;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{Encode, encode};

use crate::{Git, Observed, job::Answer, repository, result};

impl Git {
    fn ready(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        kind: u8,
    ) -> Result<Ref<'_, Observed>, Error> {
        if self.state.borrow().results.get(&rd).ok_or(Error::Gone)?.state.kind
            != kind
        {
            return Err(Error::Invalid);
        }
        self.pump(ctx, rd)?;
        let observed =
            Ref::filter_map(self.state.borrow(), |s| s.results.get(&rd))
                .map_err(|_| Error::Gone)?;
        if !observed.state.ready {
            return Err(Error::Busy);
        }
        if !observed.state.error.is_empty() {
            return Err(named(&observed.state.error));
        }
        Ok(observed)
    }
}

impl repository::Api for Git {
    fn status(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        self.query(ctx, rd, 1, None)
    }

    fn diff(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        file: repository::File,
    ) -> Result<Rd, Error> {
        self.query(ctx, rd, 2, Some(file))
    }

    fn hunks(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        file: repository::File,
    ) -> Result<Rd, Error> {
        self.query(ctx, rd, 4, Some(file))
    }

    fn blame(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        file: repository::File,
    ) -> Result<Rd, Error> {
        self.query(ctx, rd, 3, Some(file))
    }
    fn branches(&self, ctx: &dyn Calls, rd: Rd) -> Result<Rd, Error> {
        self.catalog_query(ctx, rd, crate::job::Request::Branches)
    }
    fn log(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: repository::Log,
    ) -> Result<Rd, Error> {
        self.catalog_query(ctx, rd, crate::job::Request::log(request)?)
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        commit: result::Oid,
    ) -> Result<Rd, Error> {
        self.catalog_query(ctx, rd, crate::job::Request::show(commit)?)
    }
    fn stage(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        hunk: repository::Hunk,
    ) -> Result<Rd, Error> {
        self.action(ctx, rd, &hunk, false)
    }
    fn reset(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        hunk: repository::Hunk,
    ) -> Result<Rd, Error> {
        self.action(ctx, rd, &hunk, true)
    }
    fn checkout(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        branch: Vec<u8>,
    ) -> Result<Rd, Error> {
        self.catalog_query(ctx, rd, crate::job::Request::checkout(branch)?)
    }
}

impl result::Api for Git {
    fn state(&self, ctx: &dyn Calls, rd: Rd) -> Result<result::State, Error> {
        self.pump(ctx, rd)?;
        self.state
            .borrow()
            .results
            .get(&rd)
            .map(|r| r.state.clone())
            .ok_or(Error::Gone)
    }

    fn status(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Status, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 1)?;
        let Some(Answer::Status { head, items, .. }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        let range = range(items.len(), &page)?;
        bounded(result::Status {
            head: head.clone(),
            total: items.len() as u64,
            items: items[range].to_vec(),
        })
    }

    fn diff(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Bytes,
    ) -> Result<result::Diff, Error> {
        if page.len > 65536 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 2)?;
        let Some(Answer::File { patch, .. }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        bytes_page(patch, &page)
    }

    fn hunks(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Hunks, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 4)?;
        let Some(Answer::File { hunks, .. }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        let range = range(hunks.len(), &page)?;
        bounded(result::Hunks {
            total: hunks.len() as u64,
            items: hunks[range].to_vec(),
        })
    }

    fn blame(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Blame, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 3)?;
        let Some(Answer::Blame { items, .. }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        let range = range(items.len(), &page)?;
        bounded(result::Blame {
            total: items.len() as u64,
            items: items[range].to_vec(),
        })
    }
    fn branches(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Branches, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 5)?;
        let Some(Answer::Branches { head, items, .. }) = &observed.answer
        else {
            return Err(Error::Invalid);
        };
        let range = range(items.len(), &page)?;
        bounded(result::Branches {
            head: head.clone(),
            total: items.len() as u64,
            items: items[range].to_vec(),
        })
    }

    fn log(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Commits, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 6)?;
        let Some(Answer::Commits { items, .. }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        let range = range(items.len(), &page)?;
        bounded(result::Commits {
            total: items.len() as u64,
            items: items[range].to_vec(),
        })
    }

    fn show(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Bytes,
    ) -> Result<result::Diff, Error> {
        if page.len > 65536 {
            return Err(Error::Invalid);
        }
        let observed = self.ready(ctx, rd, 10)?;
        let Some(Answer::Show { bytes }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        bytes_page(bytes, &page)
    }

    fn blocked(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: result::Page,
    ) -> Result<result::Paths, Error> {
        if page.count > 256 {
            return Err(Error::Invalid);
        }
        if self.state.borrow().results.get(&rd).ok_or(Error::Gone)?.state.kind
            != 9
        {
            return Err(Error::Invalid);
        }
        self.pump(ctx, rd)?;
        let state = self.state.borrow();
        let observed = state.results.get(&rd).ok_or(Error::Gone)?;
        if !observed.state.ready {
            return Err(Error::Busy);
        }
        if observed.state.error != "WouldOverwrite" {
            return Err(Error::Invalid);
        }
        let Some(Answer::Checkout { report }) = &observed.answer else {
            return Err(Error::Invalid);
        };
        let paths = report.blocked.as_ref().ok_or(Error::Unsupported)?;
        let range = range(paths.len(), &page)?;
        bounded(result::Paths {
            total: paths.len() as u64,
            items: paths[range].to_vec(),
        })
    }
}

fn range(
    total: usize,
    page: &result::Page,
) -> Result<core::ops::Range<usize>, Error> {
    let first = usize::try_from(page.first).map_err(|_| Error::Invalid)?;
    if page.count > 256 || first > total {
        return Err(Error::Invalid);
    }
    let end = first
        .checked_add(page.count as usize)
        .ok_or(Error::Invalid)?
        .min(total);
    Ok(first..end)
}

fn bounded<T: Encode>(value: T) -> Result<T, Error> {
    (encode(&value).len() <= 1 << 20).then_some(value).ok_or(Error::NoSpace)
}

fn named(name: &str) -> Error {
    match name {
        "Denied" => Error::Denied,
        "Invalid" => Error::Invalid,
        "NoSpace" => Error::NoSpace,
        "Gone" => Error::Gone,
        "Closed" => Error::Closed,
        "Busy" => Error::Busy,
        "Stale" => Error::Stale,
        "Cancelled" => Error::Cancelled,
        _ => Error::Unsupported,
    }
}

fn bytes_page(
    bytes: &[u8],
    page: &result::Bytes,
) -> Result<result::Diff, Error> {
    let at = usize::try_from(page.at).map_err(|_| Error::Invalid)?;
    if at > bytes.len() || page.len > 65536 {
        return Err(Error::Invalid);
    }
    let end = at
        .checked_add(page.len as usize)
        .ok_or(Error::Invalid)?
        .min(bytes.len());
    bounded(result::Diff {
        total: bytes.len() as u64,
        at: page.at,
        bytes: bytes[at..end].to_vec(),
    })
}
