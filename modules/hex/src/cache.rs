//! The requested text prefix and the last accepted call's touched rows.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_text_api::{bytes, readback};

use crate::{Hex, projection, source};

const CACHE_BYTES: usize = 8 << 20;

#[derive(Clone)]
pub struct Change {
    before: u64,
    after: u64,
    length: u64,
    rows: BTreeSet<u64>,
}

fn size(length: u64) -> Result<u64, Error> {
    length
        .div_ceil(16)
        .checked_mul((projection::width(length) + 60) as u64)
        .ok_or(Error::NoSpace)
}

fn touched(edits: &[bytes::Edit]) -> BTreeSet<u64> {
    let mut rows = BTreeSet::new();
    for edit in edits {
        rows.extend(edit.at / 16..=(edit.at + edit.len - 1) / 16);
    }
    rows
}

fn patched(cache: &mut [u8], length: u64, edits: &[bytes::Edit]) {
    for edit in edits {
        for (i, byte) in edit.bytes.iter().enumerate() {
            projection::patch(cache, length, edit.at + i as u64, *byte);
        }
    }
}

impl Hex {
    pub(super) fn observed(
        &self,
        rd: Rd,
        cursor: u64,
        snapshot: &bytes::Snapshot,
        dirty: bool,
        overflow: bool,
    ) -> Result<bool, Error> {
        let mut state = self.state.borrow_mut();
        let view = state.views.get_mut(&rd).ok_or(Error::Gone)?;
        let own = view.own.take() == Some(snapshot.revision);
        let changed = view.revision != snapshot.revision
            || view.length != snapshot.length
            || overflow
            || dirty && !own;
        if changed {
            view.cache.clear();
            view.last = None;
        }
        view.revision = snapshot.revision;
        view.length = snapshot.length;
        view.cursor = cursor;
        Ok(changed)
    }

    pub(super) fn committed(
        &self,
        rd: Rd,
        before: &bytes::Snapshot,
        after: u64,
        edits: &[bytes::Edit],
    ) {
        let mut state = self.state.borrow_mut();
        let Some(view) = state.views.get_mut(&rd) else { return };
        patched(&mut view.cache, before.length, edits);
        view.revision = after;
        view.own = Some(after);
        view.last = Some(Change {
            before: before.revision,
            after,
            length: before.length,
            rows: touched(edits),
        });
    }

    pub(super) fn cached(
        &self,
        rd: Rd,
        snapshot: &bytes::Snapshot,
        at: u64,
        len: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let end = at.saturating_add(len as u64).min(size(snapshot.length)?);
        if at >= end {
            return Ok(Some(Vec::new()));
        }
        let state = self.state.borrow();
        let view = state.views.get(&rd).ok_or(Error::Gone)?;
        if end > view.cache.len() as u64 {
            return Ok(None);
        }
        let from = usize::try_from(at).map_err(|_| Error::Invalid)?;
        let to = usize::try_from(end).map_err(|_| Error::Invalid)?;
        Ok(Some(view.cache[from..to].to_vec()))
    }

    pub(super) fn cached_read(
        &self,
        rd: Rd,
        snapshot: &bytes::Snapshot,
        at: u64,
        bytes: &[u8],
    ) {
        let mut state = self.state.borrow_mut();
        let Some(view) = state.views.get_mut(&rd) else { return };
        if view.revision != snapshot.revision || at > view.cache.len() as u64 {
            return;
        }
        let from = view.cache.len() - usize::try_from(at).unwrap_or(0);
        let Some(more) = bytes.get(from..) else { return };
        if more.len() <= CACHE_BYTES - view.cache.len() {
            view.cache.extend_from_slice(more);
        }
    }

    pub(super) fn changed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<readback::Changed, Error> {
        if expected == 0 {
            return Err(Error::Invalid);
        }
        let snapshot = self.snapshot(ctx, rd)?;
        let last = self
            .state
            .borrow()
            .views
            .get(&rd)
            .and_then(|v| v.last.clone())
            .ok_or(Error::Stale)?;
        if expected != last.before
            || snapshot.revision != last.after
            || snapshot.length != last.length
        {
            return Err(Error::Stale);
        }
        corrections(ctx, self.held(rd)?.1, &snapshot, &last.rows)
    }
}

fn corrections(
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    snapshot: &bytes::Snapshot,
    rows: &BTreeSet<u64>,
) -> Result<readback::Changed, Error> {
    let mut edits = Vec::new();
    let width = projection::width(snapshot.length);
    for index in rows {
        let at = index * 16;
        let len = u32::try_from((snapshot.length - at).min(16))
            .map_err(|_| Error::Invalid)?;
        let bytes = source::read(ctx, h, snapshot.revision, at, len)?;
        let row = projection::row(at, &bytes, width);
        let text = String::from_utf8(row[..width + 60].to_vec())
            .map_err(|_| Error::Invalid)?;
        edits.push(readback::Patch { at: index * (width + 60) as u64, text });
    }
    source::expected(&source::snapshot(ctx, h)?, snapshot.revision)?;
    Ok(readback::Changed {
        revision: snapshot.revision,
        length: size(snapshot.length)?,
        edits,
    })
}
