//! Bounded reads of a granted Source lease.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::{ops, source2};

const CHUNK: u32 = 65_536;

pub struct Input {
    handle: Handle,
    length: u64,
}

impl Input {
    pub(super) fn open(
        ctx: &dyn Calls,
        rd: Rd,
        limit: usize,
    ) -> Result<Self, Error> {
        let issuer = ctx.open(rd, Rights::READ)?;
        let lease = source2::Call(&mut &*ctx, issuer).lease();
        if lease.is_err() {
            ops::close(ctx, issuer)?;
        }
        let lease = lease?;
        if lease.length > limit as u64 {
            ops::close(ctx, issuer)?;
            return Err(Error::NoSpace);
        }
        let opened = ctx.open(lease.over, Rights::READ);
        let closed = ops::close(ctx, issuer);
        if let (Ok(handle), Err(_)) = (&opened, &closed) {
            ops::close(ctx, *handle)?;
        }
        closed?;
        let handle = opened?;
        Ok(Self { handle, length: lease.length })
    }

    pub(super) fn bytes(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let length =
            usize::try_from(self.length).map_err(|_| Error::NoSpace)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|_| Error::NoSpace)?;
        while bytes.len() < length {
            let at = bytes.len() as u64;
            let count =
                u32::try_from((length - bytes.len()).min(CHUNK as usize))
                    .map_err(|_| Error::NoSpace)?;
            let part = ops::read(ctx, self.handle, at, count)?;
            let valid = !part.is_empty() && part.len() <= count as usize;
            valid.then_some(()).ok_or(Error::Stale)?;
            bytes.extend_from_slice(&part);
        }
        Ok(bytes)
    }

    pub(super) fn validate(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let final_read = ops::read(ctx, self.handle, self.length, 0)?;
        if final_read.is_empty() { Ok(()) } else { Err(Error::Stale) }
    }

    pub(super) fn close(self, ctx: &dyn Calls) -> Result<(), Error> {
        ops::close(ctx, self.handle)
    }
}

#[cfg(test)]
mod tests;
