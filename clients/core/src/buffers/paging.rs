//! Global coordinates over one bounded resident presentation window.

use alloc::format;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Hash, Rd};
use reovim_sdk::ops;
use reovim_text_api::{bytes, pages, text};

use super::{Buffers, Draft};

const EAGER_BYTES: u64 = 64 << 20;

#[derive(Clone)]
pub struct Paging {
    pub shape: pages::Shape,
    pub first: u64,
}

impl Paging {
    pub fn origin(&self) -> u64 {
        self.first * u64::from(self.shape.stride)
    }
}

pub const fn present(draft: &Draft) -> bool {
    draft.paging.is_some()
}

pub fn admit(
    mut ctx: &dyn Calls,
    h: Handle,
    apis: &[Hash],
) -> Result<Option<Paging>, Error> {
    if !apis.contains(&pages::hash()) {
        return Ok(None);
    }
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    validate(&shape)?;
    Ok((shape.length > EAGER_BYTES).then_some(Paging { shape, first: 0 }))
}

pub fn reload(
    mut ctx: &dyn Calls,
    h: Handle,
    first: Option<u64>,
) -> Result<Option<Paging>, Error> {
    let Some(first) = first else { return Ok(None) };
    let shape = pages::Call(&mut ctx, h).snapshot()?;
    validate(&shape)?;
    let first = first.min(shape.rows.saturating_sub(1));
    Ok(Some(Paging { shape, first }))
}

pub(super) fn validate(shape: &pages::Shape) -> Result<(), Error> {
    if shape.generation == 0 || shape.stride == 0 {
        return Err(Error::Invalid);
    }
    if shape.stride > 65_536 {
        return Err(Error::NoSpace);
    }
    if shape.rows.checked_mul(u64::from(shape.stride)) != Some(shape.length) {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn count(shape: &pages::Shape, first: u64) -> u32 {
    u32::try_from(
        (shape.rows - first).min(256).min(65_536 / u64::from(shape.stride)),
    )
    .unwrap_or(0)
}

fn fetched(
    mut ctx: &dyn Calls,
    h: Handle,
    shape: &pages::Shape,
    first: u64,
    count: u32,
) -> Result<Vec<u8>, Error> {
    let page = pages::Page { expected: shape.generation, first, count };
    let window = pages::Call(&mut ctx, h).read(page)?;
    let bytes = window.text.into_bytes();
    let expected =
        u64::from(count).min(shape.rows - first) * u64::from(shape.stride);
    if window.generation != shape.generation
        || window.first != first
        || bytes.len() as u64 != expected
    {
        return Err(Error::Stale);
    }
    let held = Paging { shape: shape.clone(), first };
    validate_body(Some(&held), &bytes)?;
    if pages::Call(&mut ctx, h).snapshot()? != *shape {
        return Err(Error::Stale);
    }
    Ok(bytes)
}

pub fn presentation(
    mut ctx: &dyn Calls,
    h: Handle,
    byte_source: bool,
    page: Option<&Paging>,
) -> Result<Vec<u8>, Error> {
    if byte_source {
        let snapshot = bytes::Call(&mut ctx, h).snapshot()?;
        return Ok(format!(
            "{} bytes; mount a view to inspect\n",
            snapshot.length
        )
        .into_bytes());
    }
    if let Some(page) = page {
        return fetched(
            ctx,
            h,
            &page.shape,
            page.first,
            count(&page.shape, page.first),
        );
    }
    ops::whole(ctx, h)
}

pub fn local(draft: &Draft, edit: &text::Edit) -> Result<text::Edit, Error> {
    let Some(page) = &draft.paging else { return Ok(edit.clone()) };
    if edit.len != edit.text.len() as u64 {
        return Err(Error::Invalid);
    }
    let at = edit.at.checked_sub(page.origin()).ok_or(Error::Unsupported)?;
    Ok(text::Edit { at, len: edit.len, text: edit.text.clone() })
}

pub fn validate_body(page: Option<&Paging>, bytes: &[u8]) -> Result<(), Error> {
    let Some(page) = page else { return Ok(()) };
    let stride =
        usize::try_from(page.shape.stride).map_err(|_| Error::NoSpace)?;
    if !bytes.len().is_multiple_of(stride) {
        return Err(Error::Invalid);
    }
    if !bytes.chunks(stride).all(|row| {
        row.last() == Some(&b'\n') && !row[..row.len() - 1].contains(&b'\n')
    }) {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Buffers {
    pub(super) fn paged_edits(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: &[text::Edit],
    ) -> Result<(), Error> {
        let (page, h, pending, generation, resident) =
            self.on(rd, |draft| {
                (
                    draft.paging.clone(),
                    draft.h,
                    // Behind, the rows to load are of a newer text.
                    draft.local_changes() || draft.stale.is_some(),
                    draft.generation,
                    draft.bytes.len() as u64,
                )
            })?;
        let Some(mut page) = page else { return Ok(()) };
        let Some(first) = edits.iter().map(|edit| edit.at).min() else {
            return Ok(());
        };
        let last = checked_edits(edits, page.shape.length)?;
        if first >= page.origin() && last <= page.origin() + resident {
            return Ok(());
        }
        if pending {
            return Err(Error::Unsupported);
        }
        page.first = (first / u64::from(page.shape.stride)).saturating_sub(64);
        let count = count(&page.shape, page.first);
        let end =
            page.origin() + u64::from(count) * u64::from(page.shape.stride);
        if last > end {
            return Err(Error::Unsupported);
        }
        let bytes = fetched(ctx, h, &page.shape, page.first, count)?;
        self.on(rd, |draft| recentered(draft, generation, page, bytes))?
    }
}

fn checked_edits(edits: &[text::Edit], length: u64) -> Result<u64, Error> {
    let mut last = 0;
    for edit in edits {
        if edit.len != edit.text.len() as u64 {
            return Err(Error::Invalid);
        }
        let end = edit.at.checked_add(edit.len).ok_or(Error::Invalid)?;
        if end > length {
            return Err(Error::Invalid);
        }
        last = last.max(end);
    }
    Ok(last)
}

struct Request {
    page: Paging,
    generation: u64,
    h: Handle,
    cached: Option<Vec<u8>>,
    pending: bool,
}

fn cached(draft: &Draft, from: u64, len: u64) -> Option<Vec<u8>> {
    let origin = draft.paging.as_ref()?.origin();
    let from = usize::try_from(from.checked_sub(origin)?).ok()?;
    let len = usize::try_from(len).ok()?;
    draft.bytes.get(from..from.checked_add(len)?).map(<[u8]>::to_vec)
}

fn request(draft: &Draft, page: &pages::Page) -> Result<Request, Error> {
    let held = draft.paging.as_ref().ok_or(Error::Unsupported)?;
    if page.expected == 0 {
        return Err(Error::Invalid);
    }
    if page.expected != draft.generation {
        return Err(Error::Stale);
    }
    if page.first > held.shape.rows {
        return Err(Error::Invalid);
    }
    if page.count > 256 {
        return Err(Error::NoSpace);
    }
    let count = u64::from(page.count).min(held.shape.rows - page.first);
    let from = page.first * u64::from(held.shape.stride);
    let len = count * u64::from(held.shape.stride);
    if len > 65_536 {
        return Err(Error::NoSpace);
    }
    Ok(Request {
        page: held.clone(),
        generation: draft.generation,
        h: draft.h,
        cached: cached(draft, from, len),
        pending: draft.local_changes(),
    })
}

impl pages::Api for Buffers {
    fn snapshot(&self, _: &dyn Calls, rd: Rd) -> Result<pages::Shape, Error> {
        self.on(rd, |draft| {
            let mut shape =
                draft.paging.as_ref().ok_or(Error::Unsupported)?.shape.clone();
            shape.generation = draft.generation;
            Ok(shape)
        })?
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: pages::Page,
    ) -> Result<pages::Window, Error> {
        let request = self.on(rd, |draft| request(draft, &page))??;
        let bytes = match request.cached {
            Some(bytes) => bytes,
            None if request.pending => return Err(Error::Busy),
            None => self.fresh_page(ctx, rd, &request, &page)?,
        };
        let text = alloc::string::String::from_utf8(bytes)
            .map_err(|_| Error::Invalid)?;
        Ok(pages::Window {
            generation: request.generation,
            first: page.first,
            text,
        })
    }
}

impl Buffers {
    fn fresh_page(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: &Request,
        page: &pages::Page,
    ) -> Result<Vec<u8>, Error> {
        let bytes = fetched(
            ctx,
            request.h,
            &request.page.shape,
            page.first,
            page.count,
        )?;
        self.on(rd, |draft| {
            cache_page(draft, request.generation, page.first, &bytes)
        })??;
        Ok(bytes)
    }

    pub(super) fn paged_bytes(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        if len > 65_536 {
            return Err(Error::NoSpace);
        }
        let (page, h, generation, pending, cached) =
            self.on(rd, |draft| {
                let page = draft.paging.clone().ok_or(Error::Unsupported)?;
                let len =
                    (len as u64).min(page.shape.length.saturating_sub(at));
                Ok((
                    page,
                    draft.h,
                    draft.generation,
                    draft.local_changes(),
                    cached(draft, at, len),
                ))
            })??;
        if let Some(bytes) = cached {
            return Ok(bytes);
        }
        if pending {
            return Err(Error::Busy);
        }
        let bytes = ops::read(
            ctx,
            h,
            at,
            u32::try_from(len).map_err(|_| Error::NoSpace)?,
        )?;
        if pages::Call(&mut ctx, h).snapshot()? != page.shape {
            return Err(Error::Stale);
        }
        if self.on(rd, |draft| draft.generation)? != generation {
            return Err(Error::Stale);
        }
        Ok(bytes)
    }
}

pub fn same_shape(
    draft: &Draft,
    shape: Option<&pages::Shape>,
) -> Result<(), Error> {
    let Some(shape) = shape else { return Ok(()) };
    validate(shape)?;
    let old = &draft.paging.as_ref().ok_or(Error::Stale)?.shape;
    if (shape.length, shape.rows, shape.stride)
        != (old.length, old.rows, old.stride)
    {
        return Err(Error::Stale);
    }
    Ok(())
}

fn recentered(
    draft: &mut Draft,
    generation: u64,
    page: Paging,
    bytes: Vec<u8>,
) -> Result<(), Error> {
    if draft.generation != generation {
        return Err(Error::Stale);
    }
    draft.bytes = super::Rc::new(bytes);
    draft.paging = Some(page);
    Ok(())
}

fn cache_page(
    draft: &mut Draft,
    generation: u64,
    first: u64,
    bytes: &[u8],
) -> Result<(), Error> {
    if draft.generation != generation || draft.local_changes() {
        return Err(Error::Stale);
    }
    if !bytes.is_empty() {
        let page = draft.paging.as_mut().ok_or(Error::Stale)?;
        draft.bytes = super::Rc::new(bytes.to_vec());
        page.first = first;
    }
    Ok(())
}
