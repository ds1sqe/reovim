//! Guarded byte ranges with a small per-query block cache.

use alloc::vec::Vec;
use core::cell::RefCell;
use reovim_kernel_interface::{Calls, Error, Handle};
use reovim_text_api::bytes;

const BLOCK: u64 = 65536;

pub struct Input<'a> {
    pub ctx: &'a dyn Calls,
    pub h: Handle,
    pub snapshot: bytes::Snapshot,
    blocks: RefCell<Vec<(u64, Vec<u8>)>>,
}

impl<'a> Input<'a> {
    pub fn new(ctx: &'a dyn Calls, h: Handle) -> Result<Self, Error> {
        let snapshot = bytes::Call(&mut &*ctx, h).snapshot()?;
        Ok(Self { ctx, h, snapshot, blocks: RefCell::default() })
    }

    pub fn range(&self, at: u64, len: u64) -> Result<(), Error> {
        let end = at.checked_add(len).ok_or(Error::Invalid)?;
        (end <= self.snapshot.length).then_some(()).ok_or(Error::Invalid)
    }

    pub fn fence(&self) -> Result<(), Error> {
        let current = bytes::Call(&mut &*self.ctx, self.h).snapshot()?;
        (current == self.snapshot).then_some(()).ok_or(Error::Stale)
    }

    fn block(&self, at: u64) -> Result<(), Error> {
        if self.blocks.borrow().iter().any(|b| b.0 == at) {
            return Ok(());
        }
        let len = (self.snapshot.length - at).min(BLOCK);
        let bytes = bytes::Call(&mut &*self.ctx, self.h).read(bytes::Read {
            expected: self.snapshot.revision,
            at,
            len: u32::try_from(len).map_err(|_| Error::Invalid)?,
        })?;
        let mut blocks = self.blocks.borrow_mut();
        if blocks.len() == 4 {
            blocks.remove(0);
        }
        blocks.push((at, bytes));
        Ok(())
    }

    pub fn read(&self, at: u64, len: usize) -> Result<Vec<u8>, Error> {
        self.range(at, len as u64)?;
        let mut out = Vec::new();
        out.try_reserve(len).map_err(|_| Error::NoSpace)?;
        let mut cursor = at;
        while out.len() < len {
            let block = cursor / BLOCK * BLOCK;
            self.block(block)?;
            let blocks = self.blocks.borrow();
            let bytes = &blocks.iter().find(|b| b.0 == block).unwrap().1;
            let start =
                usize::try_from(cursor - block).map_err(|_| Error::Invalid)?;
            let take = (len - out.len()).min(bytes.len() - start);
            out.extend_from_slice(&bytes[start..start + take]);
            cursor += take as u64;
        }
        Ok(out)
    }

    pub fn name(&self, at: u64, len: u64) -> Result<Vec<u8>, Error> {
        self.range(at, len)?;
        let size =
            usize::try_from(len.min(4097)).map_err(|_| Error::Invalid)?;
        let bytes = self.read(at, size)?;
        match bytes.iter().position(|b| *b == 0) {
            Some(end) => Ok(bytes[..end].to_vec()),
            None if len > 4096 => Err(Error::NoSpace),
            None => Err(Error::Invalid),
        }
    }
}

pub fn field(b: &[u8], at: usize, len: usize, big: bool) -> u64 {
    let bytes = &b[at..at + len];
    if big {
        bytes.iter().fold(0, |value, b| (value << 8) | u64::from(*b))
    } else {
        bytes.iter().rev().fold(0, |value, b| (value << 8) | u64::from(*b))
    }
}
