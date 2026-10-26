//! Fixed-row geometry makes the canonical projection directly pageable.

use alloc::string::String;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_text_api::{bytes, pages};

use crate::{Hex, projection, source};

impl pages::Api for Hex {
    fn snapshot(&self, ctx: &dyn Calls, rd: Rd) -> Result<pages::Shape, Error> {
        geometry(&self.snapshot(ctx, rd)?)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: pages::Page,
    ) -> Result<pages::Window, Error> {
        let snapshot = self.snapshot(ctx, rd)?;
        source::expected(&snapshot, page.expected)?;
        let shape = geometry(&snapshot)?;
        if page.count > 256 {
            return Err(Error::NoSpace);
        }
        if page.first > shape.rows {
            return Err(Error::Invalid);
        }
        let count = u64::from(page.count).min(shape.rows - page.first);
        let len = count * u64::from(shape.stride);
        if len > 65_536 {
            return Err(Error::NoSpace);
        }
        let at = page.first * u64::from(shape.stride);
        let len = usize::try_from(len).map_err(|_| Error::NoSpace)?;
        let bytes = self.read(ctx, rd, at, len);
        source::expected(&self.snapshot(ctx, rd)?, page.expected)?;
        let bytes = bytes?;
        if bytes.len() != len {
            return Err(Error::Stale);
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        Ok(pages::Window { generation: page.expected, first: page.first, text })
    }
}

fn geometry(snapshot: &bytes::Snapshot) -> Result<pages::Shape, Error> {
    let stride = u32::try_from(projection::width(snapshot.length) + 60)
        .map_err(|_| Error::NoSpace)?;
    let rows = snapshot.length.div_ceil(16);
    let length = rows.checked_mul(u64::from(stride)).ok_or(Error::NoSpace)?;
    Ok(pages::Shape { generation: snapshot.revision, length, rows, stride })
}
