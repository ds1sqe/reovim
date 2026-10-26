//! Sequential lease windows retain read-ahead and paused matcher input.

use super::{CHUNK, Fill, bounded, cut, through};
use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error};
use reovim_sdk::ops;
use reovim_search_api::search;

#[derive(Default)]
pub(super) struct Leased {
    bytes: Vec<u8>,
    read: u64,
    base: u64,
    bound: Option<usize>,
    text: Option<String>,
    binary: bool,
}

impl Leased {
    pub const fn binary(&self) -> bool {
        self.binary
    }

    pub fn slice(
        &mut self,
        fill: &mut Fill,
        ctx: &dyn Calls,
        mut budget: usize,
        found: &mut Vec<search::Match>,
    ) -> Result<(), Error> {
        if fill.line >= fill.total {
            fill.whole = true;
            return Ok(());
        }
        if !self.prepare(fill, ctx)? {
            return Ok(());
        }
        if self.binary {
            fill.whole = true;
            return Ok(());
        }
        let text = self.text.as_ref().ok_or(Error::Invalid)?;
        let natural = self.bound.ok_or(Error::Invalid)?;
        let (bound, upto) = bounded(fill, natural, text);
        through(fill, text, bound, upto, &mut budget, found)?;
        if fill.line != self.base {
            self.bytes.drain(..bound);
            self.base = fill.line;
            self.bound = None;
            self.text = None;
        }
        fill.whole = fill.line >= fill.total;
        Ok(())
    }

    /// At most one read per turn; even a long line yields between chunks.
    fn prepare(&mut self, fill: &Fill, ctx: &dyn Calls) -> Result<bool, Error> {
        if self.text.is_some() {
            return Ok(true);
        }
        self.boundary(fill)?;
        if !self.ready(fill) {
            self.fetch(fill, ctx)?;
            self.boundary(fill)?;
        }
        if self.binary {
            return Ok(true);
        }
        if !self.ready(fill) {
            return Ok(false);
        }
        let end = if self.read == fill.total {
            self.bytes.len()
        } else {
            cut(&self.bytes)
        };
        self.text = Some(
            core::str::from_utf8(&self.bytes[..end])
                .map_err(|_| Error::Invalid)?
                .into(),
        );
        Ok(true)
    }

    fn boundary(&mut self, fill: &Fill) -> Result<(), Error> {
        if self.bound.is_some() {
            return Ok(());
        }
        let natural = cut(&self.bytes);
        if self.bytes.contains(&b'\n') || self.read == fill.total {
            self.bound = Some(natural);
        }
        if natural as u64 > reovim_search_api::LINE {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn ready(&self, fill: &Fill) -> bool {
        self.read == fill.total
            || self
                .bound
                .is_some_and(|bound| self.bytes.len() >= bound + CHUNK as usize)
    }

    fn fetch(&mut self, fill: &Fill, ctx: &dyn Calls) -> Result<(), Error> {
        let len = u32::try_from((fill.total - self.read).min(u64::from(CHUNK)))
            .map_err(|_| Error::Invalid)?;
        let bytes = ops::read(ctx, fill.handle, self.read, len)?;
        if bytes.len() != len as usize {
            return Err(Error::Stale);
        }
        if self.read == 0 {
            self.binary = bytes[..bytes.len().min(8192)].contains(&0);
        }
        self.read += bytes.len() as u64;
        self.bytes.extend(bytes);
        Ok(())
    }
}
