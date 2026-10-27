//! Capture the existing presentation, never a whole source behind a page.

use super::{Draft, Error, Op, Vec, decode};
use crate::buffers::{canonical::Geometry, paging};
use reovim_kernel_interface::Handle;
use reovim_text_api::{bytes, pages};

pub(super) struct Projection {
    original: Geometry,
    kind: Kind,
}

enum Kind {
    Whole,
    Bytes(Option<bytes::Snapshot>),
    Page(paging::Paging),
}

impl Projection {
    pub(super) fn new(draft: &Draft) -> Self {
        let kind = if draft.byte_source {
            Kind::Bytes(None)
        } else {
            draft.paging.clone().map_or(Kind::Whole, Kind::Page)
        };
        Self { original: Geometry::of(draft), kind }
    }

    pub(super) const fn header(&self) -> bool {
        !matches!(self.kind, Kind::Whole)
    }

    pub(super) fn operation(&self, h: Handle) -> Op {
        Op::Call {
            h,
            api: match self.kind {
                Kind::Bytes(_) => bytes::hash(),
                _ => pages::hash(),
            },
            method: 0,
            input: Vec::new(),
        }
    }

    pub(super) fn received(
        &mut self,
        data: &[u8],
    ) -> Result<Option<Vec<u8>>, Error> {
        match &mut self.kind {
            Kind::Bytes(held) => {
                let shape: bytes::Snapshot = decode(data)?;
                let text = alloc::format!(
                    "{} bytes; mount a view to inspect\n",
                    shape.length,
                )
                .into_bytes();
                *held = Some(shape);
                Ok(Some(text))
            }
            Kind::Page(page) => {
                let shape: pages::Shape = decode(data)?;
                paging::validate(&shape)?;
                page.first = page.first.min(shape.rows.saturating_sub(1));
                page.shape = shape;
                Ok(None)
            }
            Kind::Whole => Err(Error::Invalid),
        }
    }

    pub(super) fn read(&self, h: Handle, read: usize) -> Op {
        let (origin, len) = match &self.kind {
            Kind::Page(page) => {
                let count = (page.shape.rows - page.first)
                    .min(256)
                    .min(65536 / u64::from(page.shape.stride));
                let length = count * u64::from(page.shape.stride);
                (page.origin(), length.saturating_sub(read as u64))
            }
            _ => (0, 65536),
        };
        Op::Read {
            h,
            at: origin + read as u64,
            len: u32::try_from(len).expect("bounded read"),
        }
    }

    fn page_length(&self) -> Option<u64> {
        let Kind::Page(page) = &self.kind else { return None };
        let count = (page.shape.rows - page.first)
            .min(256)
            .min(65536 / u64::from(page.shape.stride));
        Some(count * u64::from(page.shape.stride))
    }

    pub(super) fn received_read(
        &self,
        before: usize,
        count: usize,
    ) -> Result<bool, Error> {
        let Some(length) = self.page_length() else {
            return Ok(count == 0);
        };
        let read = before.checked_add(count).ok_or(Error::Invalid)? as u64;
        if read > length || (count == 0 && read != length) {
            return Err(Error::Invalid);
        }
        Ok(read == length)
    }

    pub(super) fn fence(&self, data: &[u8]) -> Result<(), Error> {
        let same = match &self.kind {
            Kind::Page(page) => decode::<pages::Shape>(data)? == page.shape,
            Kind::Bytes(Some(shape)) => {
                decode::<bytes::Snapshot>(data)? == *shape
            }
            _ => return Err(Error::Invalid),
        };
        if same { Ok(()) } else { Err(Error::Stale) }
    }

    pub(super) fn install(
        &self,
        draft: &mut Draft,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        if Geometry::of(draft) != self.original {
            return Err(Error::Stale);
        }
        let page = match &self.kind {
            Kind::Page(page) => Some(page.clone()),
            _ => None,
        };
        paging::validate_body(page.as_ref(), &bytes)?;
        draft.refreshed(bytes, page)
    }
}
