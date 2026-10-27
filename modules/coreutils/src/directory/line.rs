//! One leased line window locates byte matches and reuses their text.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{ops, source};
use reovim_search_api::{LINE, search};

pub struct Line {
    pub over: Rd,
    pub path: String,
    pub number: u64,
    h: Handle,
    length: u64,
    base: u64,
    start: usize,
    end: Option<usize>,
    bytes: Vec<u8>,
}

impl Line {
    pub fn open(
        mut ctx: &dyn Calls,
        root: Rd,
        over: Rd,
        stamp: u64,
    ) -> Result<Self, Error> {
        let absolute = ops::where_is(ctx, over)?;
        let prefix = format!("{}/", ops::where_is(ctx, root)?);
        let path = absolute.strip_prefix(&prefix).unwrap_or(&absolute).into();
        let h = ctx.open(over, Rights::READ)?;
        let result = source::Call(&mut ctx, h).lease();
        ops::close(ctx, h)?;
        let lease = result?;
        let h = ctx.open(lease.over, Rights::READ)?;
        let valid = ops::info(ctx, over).map(|info| info.mtime == stamp);
        if valid != Ok(true) {
            let _ = ops::close(ctx, h);
            return Err(valid.err().unwrap_or(Error::Stale));
        }
        Ok(Self {
            over,
            path,
            number: 1,
            h,
            length: lease.length,
            base: 0,
            start: 0,
            end: None,
            bytes: Vec::new(),
        })
    }

    pub fn locate(
        &mut self,
        ctx: &dyn Calls,
        found: &search::Match,
    ) -> Result<bool, Error> {
        locate(self, ctx, found)
    }

    fn boundary(&mut self) -> bool {
        if self.end.is_some() {
            return true;
        }
        self.end = self.bytes[self.start..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|at| self.start + at + 1);
        if self.end.is_none()
            && self.base + self.bytes.len() as u64 == self.length
        {
            self.end = Some(self.bytes.len());
        }
        self.end.is_some()
    }

    fn newline(&self, end: usize) -> bool {
        end != self.start && self.bytes[end - 1] == b'\n'
    }

    fn fetch(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        self.bytes.drain(..self.start);
        self.base += self.start as u64;
        self.start = 0;
        if self.bytes.len() as u64 > LINE {
            return Err(Error::NoSpace);
        }
        let at = self.base + self.bytes.len() as u64;
        let len = u32::try_from((self.length - at).min(65_536))
            .map_err(|_| Error::Invalid)?;
        let bytes = ops::read(ctx, self.h, at, len)?;
        if bytes.len() != len as usize {
            return Err(Error::Stale);
        }
        self.bytes.extend(bytes);
        Ok(())
    }

    pub fn text(&self) -> &[u8] {
        let end = self.end.unwrap_or(self.start);
        let end = end - usize::from(self.newline(end));
        &self.bytes[self.start..end]
    }

    pub const fn column(&self, at: u64) -> u64 {
        at - (self.base + self.start as u64) + 1
    }

    pub fn close(self, ctx: &dyn Calls) {
        let _ = ops::close(ctx, self.h);
    }
}

fn locate(
    line: &mut Line,
    ctx: &dyn Calls,
    found: &search::Match,
) -> Result<bool, Error> {
    let end = found.at.checked_add(found.len).ok_or(Error::Stale)?;
    if end > line.length || found.at < line.base + line.start as u64 {
        return Err(Error::Stale);
    }
    while line.boundary() {
        let end = line.end.ok_or(Error::Invalid)?;
        if found.at < line.base + end as u64 || !line.newline(end) {
            ops::read(ctx, line.h, 0, 0)?;
            return Ok(true);
        }
        line.start = end;
        line.number += 1;
        line.end = None;
    }
    line.fetch(ctx)?;
    Ok(false)
}

#[cfg(test)]
impl Line {
    pub fn assert_bound(&self) {
        let bound = usize::try_from(LINE).unwrap() + 65_536;
        assert!(self.bytes.len() <= bound);
        assert!(self.bytes.capacity() <= 2 * bound);
    }
}
