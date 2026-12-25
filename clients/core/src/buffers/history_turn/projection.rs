//! Capture the existing presentation, never a whole source behind a page.

use super::{Draft, Error, Op, Vec, decode, encode};
use crate::buffers::{canonical::Geometry, paging, reading};
use reovim_kernel_interface::Handle;
use reovim_text_api::{bytes, pages};

pub(super) struct Projection {
    original: Geometry,
    kind: Kind,
}

enum Kind {
    Whole,
    /// Read in pieces that name their revision.
    Named(Option<bytes::Snapshot>),
    Bytes(Option<bytes::Snapshot>),
    Page(paging::Paging),
}

impl Projection {
    pub(super) fn new(draft: &Draft) -> Self {
        let kind = if draft.byte_source {
            Kind::Bytes(None)
        } else if let Some(page) = draft.paging.clone() {
            Kind::Page(page)
        } else if draft.raw {
            Kind::Named(None)
        } else {
            Kind::Whole
        };
        Self { original: Geometry::of(draft), kind }
    }

    pub(super) const fn header(&self) -> bool {
        !matches!(self.kind, Kind::Whole)
    }

    pub(super) const fn named(&self) -> bool {
        matches!(self.kind, Kind::Named(_))
    }

    pub(super) fn operation(&self, h: Handle) -> Op {
        Op::Call {
            h,
            api: match self.kind {
                Kind::Bytes(_) | Kind::Named(_) => bytes::hash(),
                _ => pages::hash(),
            },
            method: 0,
            input: Vec::new(),
        }
    }

    pub(super) fn received(
        &mut self,
        data: &[u8],
        head: u64,
    ) -> Result<Option<Vec<u8>>, Error> {
        match &mut self.kind {
            Kind::Named(shown) => {
                let shape: bytes::Snapshot = decode(data)?;
                (shape.revision == head).then_some(()).ok_or(Error::Stale)?;
                let empty = shape.length == 0;
                *shown = Some(shape);
                Ok(empty.then(Vec::new))
            }
            Kind::Bytes(shown) => {
                let shape: bytes::Snapshot = decode(data)?;
                let text = alloc::format!(
                    "{} bytes; mount a view to inspect\n",
                    shape.length,
                )
                .into_bytes();
                *shown = Some(shape);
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
        let at = read as u64;
        if let Kind::Named(Some(shape)) = &self.kind {
            let input = encode(&reading::piece(shape, read));
            return Op::Call { h, api: bytes::hash(), method: 1, input };
        }
        let (origin, len) = match &self.kind {
            Kind::Page(page) => {
                let count = (page.shape.rows - page.first)
                    .min(256)
                    .min(65536 / u64::from(page.shape.stride));
                let length = count * u64::from(page.shape.stride);
                (page.origin(), length.saturating_sub(at))
            }
            _ => (0, 65536),
        };
        Op::Read {
            h,
            at: origin + at,
            len: u32::try_from(len).expect("bounded read"),
        }
    }

    fn known_length(&self) -> Option<u64> {
        let page = match &self.kind {
            Kind::Page(page) => page,
            Kind::Named(shape) => return shape.as_ref().map(|s| s.length),
            _ => return None,
        };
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
        let Some(length) = self.known_length() else {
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
