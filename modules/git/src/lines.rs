//! Incremental line boundaries; hashes reject inequality, never prove equality.

use crate::memory::Held;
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
        held: &mut Held,
    ) -> Result<bool, Error> {
        while self.at < bytes.len() && *budget > 0 {
            self.scan(bytes[self.at], held)?;
            *budget -= 1;
        }
        if self.at == bytes.len() && self.start != self.at {
            self.line(held)?;
        }
        Ok(self.at == bytes.len())
    }

    fn scan(&mut self, byte: u8, held: &mut Held) -> Result<(), Error> {
        if byte == 0 {
            return Err(Error::Unsupported);
        }
        self.at += 1;
        self.hash = self.hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte);
        if byte == b'\n' {
            self.line(held)?;
        }
        Ok(())
    }

    fn line(&mut self, held: &mut Held) -> Result<(), Error> {
        let limit = TRACE / 4 / core::mem::size_of::<Line>();
        held.bounded(&mut self.items, 1, limit)?;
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
