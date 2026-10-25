//! Symbol identity is its table and index, including extended references.

use crate::{header::Layout, input::Input, sections};
use alloc::vec::Vec;
use reovim_elf_api::elf;
use reovim_kernel_interface::Error;

pub struct Table {
    pub section: elf::Section,
    pub strings: elf::Section,
    pub indices: Option<elf::Section>,
    pub total: u64,
}

pub fn table(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    index: u64,
) -> Result<Table, Error> {
    let section = sections::raw(input, h, layout, index)?.record;
    let minimum = if layout.wide { 24 } else { 16 };
    if !matches!(section.kind, 2 | 11)
        || section.entry_size < minimum
        || section.len % section.entry_size != 0
    {
        return Err(Error::Invalid);
    }
    let strings =
        sections::raw(input, h, layout, u64::from(section.link))?.record;
    if strings.kind != 3 {
        return Err(Error::Invalid);
    }
    let total = section.len / section.entry_size;
    if u64::from(section.info) > total {
        return Err(Error::Invalid);
    }
    let mut indices = None;
    for other in 0..h.section_count {
        let candidate = sections::raw(input, h, layout, other)?.record;
        if candidate.kind == 18 && u64::from(candidate.link) == index {
            extended(&candidate, total, &mut indices)?;
        }
    }
    Ok(Table { section, strings, indices, total })
}

fn extended(
    section: &elf::Section,
    total: u64,
    found: &mut Option<elf::Section>,
) -> Result<(), Error> {
    if found.is_some()
        || section.entry_size != 4
        || section.len != total.checked_mul(4).ok_or(Error::Invalid)?
    {
        return Err(Error::Invalid);
    }
    *found = Some(section.clone());
    Ok(())
}

pub fn record(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    table: &Table,
    index: u64,
) -> Result<elf::Symbol, Error> {
    let at = index
        .checked_mul(table.section.entry_size)
        .and_then(|offset| table.section.at.checked_add(offset))
        .ok_or(Error::Invalid)?;
    let bytes = input.read(at, if layout.wide { 24 } else { 16 })?;
    let v = |at, len| layout.value(&bytes, at, len);
    let (info, other, raw, value, size) = if layout.wide {
        (bytes[4], bytes[5], v(6, 2), v(8, 8), v(16, 8))
    } else {
        (bytes[12], bytes[13], v(14, 2), v(4, 4), v(8, 4))
    };
    let section = resolved(input, h, layout, table, index, raw)?;
    Ok(elf::Symbol {
        index,
        name: sections::name(
            input,
            &table.strings,
            u32::try_from(v(0, 4)).map_err(|_| Error::Invalid)?,
        )?,
        value,
        size,
        info,
        other,
        raw_section: u32::try_from(raw).map_err(|_| Error::Invalid)?,
        section,
    })
}

fn resolved(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    table: &Table,
    index: u64,
    raw: u64,
) -> Result<u64, Error> {
    if raw != 0xffff {
        if raw < 0xff00 && raw != 0 && raw >= h.section_count {
            return Err(Error::Invalid);
        }
        return Ok(raw);
    }
    let indices = table.indices.as_ref().ok_or(Error::Invalid)?;
    let at = index
        .checked_mul(4)
        .and_then(|offset| indices.at.checked_add(offset))
        .ok_or(Error::Invalid)?;
    let section = layout.value(&input.read(at, 4)?, 0, 4);
    (section < h.section_count).then_some(section).ok_or(Error::Invalid)
}

pub fn records(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    query: &elf::SymbolPage,
) -> Result<elf::Symbols, Error> {
    let table = table(input, h, layout, query.table)?;
    let end = sections::page(table.total, query.first, query.count)?;
    let mut items = Vec::new();
    let mut used = 20;
    for index in query.first..end {
        let record = record(input, h, layout, &table, index)?;
        sections::budget(&mut used, 42 + record.name.len())?;
        items.push(record);
    }
    Ok(elf::Symbols { revision: h.revision, total: table.total, items })
}
