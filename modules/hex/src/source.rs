//! Source leases, guarded projection and forwarding use declared calls only.

use alloc::vec::Vec;

use reovim_hex_api::hex;
use reovim_kernel_interface::{Calls, Error, Handle, Hash, Kind, Rd, Rights};
use reovim_sdk::ops;
use reovim_text_api::{bytes, history, publish, seen, text, write_guard};

use crate::{Hex, projection};

pub fn snapshot(
    mut ctx: &dyn Calls,
    h: Handle,
) -> Result<bytes::Snapshot, Error> {
    bytes::Call(&mut ctx, h).snapshot()
}

pub const fn expected(
    snapshot: &bytes::Snapshot,
    expected: u64,
) -> Result<(), Error> {
    if expected == 0 {
        return Err(Error::Invalid);
    }
    if expected != snapshot.revision {
        return Err(Error::Stale);
    }
    Ok(())
}

pub fn read(
    mut ctx: &dyn Calls,
    h: Handle,
    expected: u64,
    at: u64,
    len: u32,
) -> Result<Vec<u8>, Error> {
    bytes::Call(&mut ctx, h).read(bytes::Read { expected, at, len })
}

fn rows(
    ctx: &dyn Calls,
    h: Handle,
    state: &bytes::Snapshot,
    page: &hex::Page,
) -> Result<hex::Rows, Error> {
    expected(state, page.expected)?;
    if page.count > 256 {
        return Err(Error::NoSpace);
    }
    let total = state.length.div_ceil(16);
    if page.first > total {
        return Err(Error::Invalid);
    }
    let end = page.first.saturating_add(u64::from(page.count)).min(total);
    let mut items = Vec::new();
    for index in page.first..end {
        let at = index.checked_mul(16).ok_or(Error::Invalid)?;
        let len = u32::try_from((state.length - at).min(16))
            .map_err(|_| Error::Invalid)?;
        items.push(hex::Row {
            at,
            bytes: read(ctx, h, page.expected, at, len)?,
        });
    }
    expected(&snapshot(ctx, h)?, page.expected)?;
    Ok(hex::Rows { revision: page.expected, length: state.length, items })
}

fn projected(
    ctx: &dyn Calls,
    h: Handle,
    state: &bytes::Snapshot,
    at: u64,
    len: usize,
) -> Result<Vec<u8>, Error> {
    let width = projection::width(state.length);
    let stride = (width + 60) as u64;
    let size =
        state.length.div_ceil(16).checked_mul(stride).ok_or(Error::NoSpace)?;
    let end = at.saturating_add(len as u64).min(size);
    if at >= end {
        return Ok(Vec::new());
    }
    let first = at / stride;
    let last = (end - 1) / stride;
    let start = first * 16;
    let finish =
        (last + 1).checked_mul(16).ok_or(Error::NoSpace)?.min(state.length);
    let mut result = Vec::new();
    let mut offset = start;
    while offset < finish {
        let len = u32::try_from((finish - offset).min(65_536))
            .map_err(|_| Error::NoSpace)?;
        let source = read(ctx, h, state.revision, offset, len)?;
        formatted(&mut result, &source, offset, width, at, end)?;
        offset += u64::from(len);
    }
    expected(&snapshot(ctx, h)?, state.revision)?;
    Ok(result)
}

fn formatted(
    out: &mut Vec<u8>,
    source: &[u8],
    at: u64,
    width: usize,
    start: u64,
    end: u64,
) -> Result<(), Error> {
    let stride = (width + 60) as u64;
    for (i, bytes) in source.chunks(16).enumerate() {
        let index = at / 16 + i as u64;
        let row = projection::row(index * 16, bytes, width);
        let from =
            usize::try_from(start.saturating_sub(index * stride).min(stride))
                .map_err(|_| Error::Invalid)?;
        let to =
            usize::try_from(end.saturating_sub(index * stride).min(stride))
                .map_err(|_| Error::Invalid)?;
        out.extend_from_slice(&row[from..to]);
    }
    Ok(())
}

fn consistent(
    mut read: impl FnMut() -> Result<Vec<u8>, Error>,
) -> Result<Vec<u8>, Error> {
    for _ in 0..3 {
        let answer = read();
        if answer != Err(Error::Stale) {
            return answer;
        }
    }
    Err(Error::Busy)
}

impl Hex {
    pub(super) fn held(&self, rd: Rd) -> Result<(Rd, Handle, u64), Error> {
        let state = self.state.borrow();
        let view = state.views.get(&rd).ok_or(Error::Gone)?;
        Ok((view.source, view.held.ok_or(Error::Closed)?, view.cursor))
    }

    pub(super) fn snapshot(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<bytes::Snapshot, Error> {
        let (source, h, cursor) = self.held(rd)?;
        let (events, cursor) = ops::since(ctx, cursor)?;
        if events.iter().any(|e| e.rd == source && e.kind == Kind::Gone) {
            let _ = self.retired(ctx, rd);
            return Err(Error::Gone);
        }
        let overflow = events.iter().any(|e| e.kind == Kind::Overflow);
        let dirty =
            events.iter().any(|e| e.rd == source && e.kind == Kind::Modify);
        let snapshot = snapshot(ctx, h)?;
        let changed = self.observed(rd, cursor, &snapshot, dirty, overflow)?;
        if changed {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(snapshot)
    }

    pub(super) fn rows(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: &hex::Page,
    ) -> Result<hex::Rows, Error> {
        let state = self.snapshot(ctx, rd)?;
        rows(ctx, self.held(rd)?.1, &state, page)
    }

    pub(super) fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        consistent(|| {
            let state = self.snapshot(ctx, rd)?;
            let h = self.held(rd)?.1;
            let answer = self
                .cached(rd, &state, at, len)?
                .map_or_else(|| projected(ctx, h, &state, at, len), Ok)?;
            expected(&snapshot(ctx, h)?, state.revision)?;
            self.cached_read(rd, &state, at, &answer);
            Ok(answer)
        })
    }

    /// `many` as edits of the source at the revision they are made on.
    pub(super) fn translated(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        many: &text::Many,
    ) -> Result<(bytes::Snapshot, Vec<bytes::Edit>), Error> {
        let state = self.snapshot(ctx, rd)?;
        if many.expected != 0 {
            expected(&state, many.expected)?;
        }
        let h = self.held(rd)?.1;
        let edits = projection::edits(state.length, &many.edits, |at| {
            read(ctx, h, state.revision, at, 1)?
                .first()
                .copied()
                .ok_or(Error::Invalid)
        })?;
        Ok((state, edits))
    }

    pub(super) fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        many: &text::Many,
    ) -> Result<u64, Error> {
        let (state, edits) = self.translated(ctx, rd, many)?;
        let source = self.held(rd)?.0;
        let request =
            bytes::Replace { expected: state.revision, edits: edits.clone() };
        let h = ctx.open(source, Rights::WRITE)?;
        let mut calls = ctx;
        let result = bytes::Call(&mut calls, h).replace(request);
        let _ = ops::close(ctx, h);
        let revision = result?;
        self.committed(rd, &state, revision, &edits);
        ctx.changed(rd, Kind::Modify)?;
        Ok(revision)
    }

    pub(super) fn forward(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let declaration = if api == history::hash() {
            history::decl()
        } else if api == publish::hash() {
            publish::decl()
        } else if api == seen::hash() {
            seen::decl()
        } else if api == write_guard::hash() && number == 0 {
            // Rows of the view are no part of the file, so only a whole
            // save is passed on and never a partial write.
            write_guard::decl()
        } else {
            return Err(Error::Unsupported);
        };
        let method = declaration
            .methods
            .iter()
            .find(|m| m.number == number)
            .ok_or(Error::Unsupported)?;
        self.snapshot(ctx, rd)?;
        let source = self.held(rd)?.0;
        let result = ops::call(ctx, source, api, method, input.to_vec())?;
        self.snapshot(ctx, rd)?;
        Ok(result)
    }
}
