//! Source reads retain four blocks, independent of the requested address.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{ops, source};

pub const EAGER_BYTES: u64 = 64 << 20;
const BLOCK_BYTES: usize = 65_536;
const BLOCK: u64 = BLOCK_BYTES as u64;
const BLOCKS: usize = 4;

pub struct Input {
    pub held: Handle,
    pub length: u64,
    cache: VecDeque<(u64, Vec<u8>)>,
}

pub fn open(ctx: &dyn Calls, source: Rd) -> Result<Option<Input>, Error> {
    let Some(input) = leased(ctx, source)? else { return Ok(None) };
    if input.length <= EAGER_BYTES {
        let _ = ops::close(ctx, input.held);
        return Ok(None);
    }
    Ok(Some(input))
}

fn leased(mut ctx: &dyn Calls, source: Rd) -> Result<Option<Input>, Error> {
    if !ops::info(ctx, source)?.apis.contains(&source::hash()) {
        return Ok(None);
    }
    let h = ctx.open(source, Rights::READ)?;
    let lease = source::Call(&mut ctx, h).lease();
    let _ = ops::close(ctx, h);
    let lease = lease?;
    let held = ctx.open(lease.over, Rights::READ)?;
    Ok(Some(Input::new(held, lease.length)))
}

/// How many bytes `source` has now.
pub fn length(ctx: &dyn Calls, source: Rd) -> Result<u64, Error> {
    let Some(input) = leased(ctx, source)? else {
        return crate::fetch(ctx, source).map(|bytes| bytes.len() as u64);
    };
    ops::close(ctx, input.held).map(|()| input.length)
}

impl Input {
    pub const fn new(held: Handle, length: u64) -> Self {
        Self { held, length, cache: VecDeque::new() }
    }

    pub const fn budget() -> usize {
        BLOCKS * (BLOCK_BYTES + core::mem::size_of::<(u64, Vec<u8>)>())
            + 2 * core::mem::size_of::<Self>()
    }

    pub fn validate(&self, ctx: &dyn Calls) -> Result<(), Error> {
        ops::read(ctx, self.held, 0, 0).map(|_| ())
    }

    fn fetch(&self, ctx: &dyn Calls, at: u64) -> Result<Vec<u8>, Error> {
        let len = u32::try_from((self.length - at).min(BLOCK))
            .map_err(|_| Error::Invalid)?;
        let bytes = ops::read(ctx, self.held, at, len)?;
        if bytes.len() as u64 != u64::from(len) {
            return Err(Error::Stale);
        }
        Ok(bytes)
    }

    fn block(&mut self, ctx: &dyn Calls, at: u64) -> Result<&[u8], Error> {
        let index = self.cache.iter().position(|block| block.0 == at);
        let block = match index {
            Some(index) => self.cache.remove(index).ok_or(Error::Invalid)?,
            None => (at, self.fetch(ctx, at)?),
        };
        if self.cache.len() == BLOCKS {
            self.cache.pop_front();
        }
        self.cache.push_back(block);
        self.cache.back().map(|block| block.1.as_slice()).ok_or(Error::Invalid)
    }

    pub fn read(
        &mut self,
        ctx: &dyn Calls,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let end = at.checked_add(len as u64).ok_or(Error::Invalid)?;
        if end > self.length || len > BLOCK_BYTES {
            return Err(Error::Invalid);
        }
        let mut bytes = Vec::with_capacity(len);
        let mut at = at;
        while at < end {
            let base = at / BLOCK * BLOCK;
            let block = self.block(ctx, base)?;
            let from =
                usize::try_from(at - base).map_err(|_| Error::Invalid)?;
            let count = usize::try_from((end - at).min(BLOCK))
                .map_err(|_| Error::Invalid)?
                .min(block.len() - from);
            bytes.extend_from_slice(&block[from..from + count]);
            at += count as u64;
        }
        Ok(bytes)
    }
}
