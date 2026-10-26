//! One sequential prefix scan locates matches without retaining whole files.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{ops, source};
use reovim_search_api::search;

#[derive(Clone)]
pub struct Location {
    pub over: Rd,
    pub line: u64,
    pub column: u64,
    path: String,
    start: u64,
    stamp: u64,
}

pub(super) struct Locator {
    pub over: Rd,
    handle: Handle,
    length: u64,
    path: String,
    stamp: u64,
    at: u64,
    line: u64,
    start: u64,
    bytes: Vec<u8>,
    base: u64,
}

impl Locator {
    pub fn open(
        ctx: &dyn Calls,
        root: Rd,
        over: Rd,
        stamp: u64,
    ) -> Result<Self, Error> {
        let absolute = ops::where_is(ctx, over)?;
        let prefix = format!("{}/", ops::where_is(ctx, root)?);
        let path = absolute.strip_prefix(&prefix).unwrap_or(&absolute).into();
        let (handle, length) = checked(ctx, over, stamp)?;
        Ok(Self {
            over,
            handle,
            length,
            path,
            stamp,
            at: 0,
            line: 1,
            start: 0,
            bytes: Vec::new(),
            base: 0,
        })
    }

    pub fn locate(
        &mut self,
        ctx: &dyn Calls,
        next: &search::Match,
    ) -> Result<Option<Location>, Error> {
        if next.at < self.at
            || next.at.checked_add(next.len).is_none_or(|end| end > self.length)
        {
            return Err(Error::Stale);
        }
        let end = self.base + self.bytes.len() as u64;
        if next.at > end {
            self.advance(end)?;
            self.fetch(ctx, end)?;
            return Ok(None);
        }
        self.advance(next.at)?;
        Ok(Some(Location {
            over: self.over,
            line: self.line,
            column: next.at - self.start + 1,
            path: self.path.clone(),
            start: self.start,
            stamp: self.stamp,
        }))
    }

    fn fetch(&mut self, ctx: &dyn Calls, end: u64) -> Result<(), Error> {
        self.base = end;
        self.bytes = ops::read(ctx, self.handle, end, 65_536)?;
        if self.bytes.is_empty() {
            return Err(Error::Stale);
        }
        Ok(())
    }

    fn advance(&mut self, end: u64) -> Result<(), Error> {
        let from =
            usize::try_from(self.at - self.base).map_err(|_| Error::Invalid)?;
        let end_index =
            usize::try_from(end - self.base).map_err(|_| Error::Invalid)?;
        for (index, _) in self.bytes[from..end_index]
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'\n')
        {
            self.line += 1;
            self.start = self.at + index as u64 + 1;
        }
        self.at = end;
        Ok(())
    }

    pub fn close(self, ctx: &dyn Calls) {
        let _ = ops::close(ctx, self.handle);
    }
}

impl Location {
    pub fn label(&self) -> String {
        let suffix = format!(":{}:{}", self.line, self.column);
        let mut path = self.path.as_str();
        if path.len() + suffix.len() > 1024 {
            let from = path
                .char_indices()
                .map(|(at, _)| at)
                .find(|at| *at >= path.len() + suffix.len() - 1021)
                .unwrap_or(path.len());
            path = &path[from..];
            return format!("...{path}{suffix}");
        }
        format!("{path}{suffix}")
    }

    pub fn validate(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let (handle, _) = checked(ctx, self.over, self.stamp)?;
        ops::close(ctx, handle)
    }

    pub fn preview(&self, ctx: &dyn Calls) -> Result<String, Error> {
        let (handle, _) = checked(ctx, self.over, self.stamp)?;
        let bytes = ops::read(ctx, handle, self.start, 4096);
        let closed = ops::close(ctx, handle);
        let bytes = bytes?;
        closed?;
        let body = String::from_utf8_lossy(&bytes);
        let mut text = self.label();
        text.push('\n');
        for line in body.lines().take(2) {
            text.push_str(line);
            text.push('\n');
        }
        if text.len() > 4096 {
            let end = text
                .char_indices()
                .map(|(at, _)| at)
                .take_while(|at| *at <= 4093)
                .last()
                .unwrap_or(0);
            text.truncate(end);
            text.push_str("...");
        }
        Ok(text)
    }
}

fn lease(mut ctx: &dyn Calls, over: Rd) -> Result<(Handle, u64), Error> {
    let h = ctx.open(over, Rights::READ)?;
    let leased = source::Call(&mut ctx, h).lease();
    ops::close(ctx, h)?;
    let leased = leased?;
    Ok((ctx.open(leased.over, Rights::READ)?, leased.length))
}

fn checked(
    ctx: &dyn Calls,
    over: Rd,
    stamp: u64,
) -> Result<(Handle, u64), Error> {
    let held = lease(ctx, over)?;
    let result = ops::info(ctx, over).and_then(|info| {
        (info.mtime == stamp).then_some(held).ok_or(Error::Stale)
    });
    result.inspect_err(|_| {
        let _ = ops::close(ctx, held.0);
    })
}
