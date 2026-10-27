//! Incremental line boundaries; hashes reject inequality, never prove equality.

use alloc::vec::Vec;
use reovim_kernel_interface::Error;

pub const TRACE: usize = 8 << 20;

#[derive(Clone, Copy)]
pub struct Line {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) hash: u64,
}

pub struct Lines {
    pub(super) items: Vec<Line>,
    at: usize,
    start: usize,
    hash: u64,
}

impl Lines {
    pub(super) const fn new() -> Self {
        Self { items: Vec::new(), at: 0, start: 0, hash: 0 }
    }

    pub(super) fn step(
        &mut self,
        bytes: &[u8],
        budget: &mut usize,
    ) -> Result<bool, Error> {
        while self.at < bytes.len() && *budget > 0 {
            self.scan(bytes[self.at])?;
            *budget -= 1;
        }
        if self.at == bytes.len() && self.start != self.at {
            self.line()?;
        }
        Ok(self.at == bytes.len())
    }

    fn scan(&mut self, byte: u8) -> Result<(), Error> {
        if byte == 0 {
            return Err(Error::Unsupported);
        }
        self.at += 1;
        self.hash = self.hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte);
        if byte == b'\n' {
            self.line()?;
        }
        Ok(())
    }

    fn line(&mut self) -> Result<(), Error> {
        let limit = TRACE / 4 / core::mem::size_of::<Line>();
        if self.items.len() == limit {
            return Err(Error::NoSpace);
        }
        if self.items.len() == self.items.capacity() {
            let grow = 1024.min(limit - self.items.len());
            self.items.try_reserve_exact(grow).map_err(|_| Error::NoSpace)?;
        }
        self.items.push(Line {
            start: self.start,
            end: self.at,
            hash: self.hash,
        });
        self.start = self.at;
        self.hash = 0;
        Ok(())
    }

    pub(super) fn at(&self, line: usize, bytes: usize) -> usize {
        self.items.get(line).map_or(bytes, |line| line.start)
    }
}
