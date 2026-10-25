//! ELF identification and checked table extents.

use crate::input::{Input, field};
use reovim_elf_api::elf;
use reovim_kernel_interface::Error;

pub struct Layout {
    pub wide: bool,
    pub big: bool,
}

impl Layout {
    pub fn value(&self, bytes: &[u8], at: usize, len: usize) -> u64 {
        field(bytes, at, len, self.big)
    }

    pub const fn word(&self) -> usize {
        if self.wide { 8 } else { 4 }
    }
}

pub fn extent(
    input: &Input<'_>,
    at: u64,
    stride: u64,
    count: u64,
    minimum: u64,
) -> Result<(), Error> {
    if count == 0 {
        return Ok(());
    }
    if stride < minimum || at == 0 {
        return Err(Error::Invalid);
    }
    input.range(at, stride.checked_mul(count).ok_or(Error::Invalid)?)
}

pub fn header(input: &Input<'_>) -> Result<(elf::Header, Layout), Error> {
    let ident = input.read(0, 16)?;
    if &ident[..4] != b"\x7fELF" {
        return Err(Error::Invalid);
    }
    if !matches!(ident[4], 1 | 2) || !matches!(ident[5], 1 | 2) || ident[6] != 1
    {
        return Err(Error::Unsupported);
    }
    let layout = Layout { wide: ident[4] == 2, big: ident[5] == 2 };
    let size = if layout.wide { 64 } else { 52 };
    let bytes = input.read(0, size)?;
    let w = layout.word();
    let v = |at, len| layout.value(&bytes, at, len);
    let mut h = elf::Header {
        revision: input.snapshot.revision,
        source_length: input.snapshot.length,
        ident,
        kind: u32::try_from(v(16, 2)).map_err(|_| Error::Invalid)?,
        machine: u32::try_from(v(18, 2)).map_err(|_| Error::Invalid)?,
        version: u32::try_from(v(20, 4)).map_err(|_| Error::Invalid)?,
        entry: v(24, w),
        program_at: v(24 + w, w),
        sections_at: v(24 + w * 2, w),
        flags: u32::try_from(v(24 + w * 3, 4)).map_err(|_| Error::Invalid)?,
        header_size: u32::try_from(v(28 + w * 3, 2))
            .map_err(|_| Error::Invalid)?,
        program_size: u32::try_from(v(30 + w * 3, 2))
            .map_err(|_| Error::Invalid)?,
        program_count: v(32 + w * 3, 2),
        section_size: u32::try_from(v(34 + w * 3, 2))
            .map_err(|_| Error::Invalid)?,
        section_count: v(36 + w * 3, 2),
        names_section: v(38 + w * 3, 2),
    };
    if h.version != 1 {
        return Err(Error::Unsupported);
    }
    if h.header_size < u32::try_from(size).map_err(|_| Error::Invalid)? {
        return Err(Error::Invalid);
    }
    input.range(0, u64::from(h.header_size))?;
    extended(input, &mut h, &layout)?;
    extent(
        input,
        h.program_at,
        u64::from(h.program_size),
        h.program_count,
        if layout.wide { 56 } else { 32 },
    )?;
    extent(
        input,
        h.sections_at,
        u64::from(h.section_size),
        h.section_count,
        if layout.wide { 64 } else { 40 },
    )?;
    if h.names_section != 0 && h.names_section >= h.section_count {
        return Err(Error::Invalid);
    }
    Ok((h, layout))
}

fn extended(
    input: &Input<'_>,
    h: &mut elf::Header,
    layout: &Layout,
) -> Result<(), Error> {
    let needed = h.program_count == 0xffff
        || h.names_section == 0xffff
        || (h.section_count == 0 && h.sections_at != 0);
    if !needed {
        return Ok(());
    }
    let size = if layout.wide { 64 } else { 40 };
    extent(input, h.sections_at, u64::from(h.section_size), 1, size)?;
    let b = input.read(
        h.sections_at,
        usize::try_from(size).map_err(|_| Error::Invalid)?,
    )?;
    let w = layout.word();
    if layout.value(&b, 4, 4) != 0 {
        return Err(Error::Invalid);
    }
    if h.section_count == 0 {
        h.section_count = layout.value(&b, 8 + w * 3, w);
    }
    if h.program_count == 0xffff {
        h.program_count = layout.value(&b, 12 + w * 4, 4);
    }
    if h.names_section == 0xffff {
        h.names_section = layout.value(&b, 8 + w * 4, 4);
    }
    Ok(())
}
