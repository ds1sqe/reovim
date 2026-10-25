use alloc::vec::Vec;
use core::ops::Range;

use reovim_client_api::draft;
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{decode, encode, ops};

pub struct Source {
    pub text: alloc::string::String,
    pub generation: u64,
    pub cells: Vec<Range<usize>>,
    markers: Vec<usize>,
}

impl Source {
    pub fn read(ctx: &dyn Calls, draft: Rd) -> Result<Self, Error> {
        let generation = generation(ctx, draft)?;
        let bytes = ops::bytes(ctx, draft)?;
        if self::generation(ctx, draft)? != generation {
            return Err(Error::Stale);
        }
        let text = alloc::string::String::from_utf8(bytes)
            .map_err(|_| Error::Invalid)?;
        let (cells, markers) = split(&text);
        Ok(Self { text, generation, cells, markers })
    }

    pub fn at(&self, byte: u64) -> Result<usize, Error> {
        let byte = usize::try_from(byte).map_err(|_| Error::Invalid)?;
        if byte > self.text.len() {
            return Err(Error::Invalid);
        }
        Ok(self.markers.partition_point(|&start| start <= byte))
    }
}

pub fn generation(ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
    decode(&ops::call(
        ctx,
        rd,
        draft::hash(),
        &draft::decl().methods[3],
        encode(&()),
    )?)
}

fn split(text: &str) -> (Vec<Range<usize>>, Vec<usize>) {
    let mut cells = Vec::new();
    let mut markers = Vec::new();
    let mut from = 0;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        if !line.starts_with("# %%") {
            continue;
        }
        if start > 0 {
            cells.push(from..start);
            markers.push(start);
        }
        from = at;
    }
    cells.push(from..text.len());
    (cells, markers)
}

#[cfg(test)]
mod tests;
