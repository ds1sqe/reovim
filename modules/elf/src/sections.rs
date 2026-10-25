//! Checked section records and their linked string tables.

use crate::{header::Layout, input::Input};
use alloc::vec::Vec;
use reovim_elf_api::elf;
use reovim_kernel_interface::Error;

pub struct Section {
    pub record: elf::Section,
    pub name: u32,
}

pub fn raw(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    index: u64,
) -> Result<Section, Error> {
    if index >= h.section_count {
        return Err(Error::Invalid);
    }
    let at = u64::from(h.section_size)
        .checked_mul(index)
        .and_then(|offset| h.sections_at.checked_add(offset))
        .ok_or(Error::Invalid)?;
    let b = input.read(at, if layout.wide { 64 } else { 40 })?;
    let v = |at, len| layout.value(&b, at, len);
    let w = layout.word();
    let record = elf::Section {
        index,
        name: Vec::new(),
        kind: u32::try_from(v(4, 4)).map_err(|_| Error::Invalid)?,
        flags: v(8, w),
        address: v(8 + w, w),
        at: v(8 + w * 2, w),
        len: v(8 + w * 3, w),
        link: u32::try_from(v(8 + w * 4, 4)).map_err(|_| Error::Invalid)?,
        info: u32::try_from(v(12 + w * 4, 4)).map_err(|_| Error::Invalid)?,
        alignment: v(16 + w * 4, w),
        entry_size: v(16 + w * 5, w),
    };
    if record.kind != 0 && record.kind != 8 {
        input.range(record.at, record.len)?;
    }
    if u64::from(record.link) >= h.section_count && record.link != 0 {
        return Err(Error::Invalid);
    }
    if matches!(record.kind, 4 | 9) && u64::from(record.info) >= h.section_count
    {
        return Err(Error::Invalid);
    }
    if record.alignment != 0 && !record.alignment.is_power_of_two() {
        return Err(Error::Invalid);
    }
    Ok(Section {
        record,
        name: u32::try_from(v(0, 4)).map_err(|_| Error::Invalid)?,
    })
}

pub fn name(
    input: &Input<'_>,
    table: &elf::Section,
    offset: u32,
) -> Result<Vec<u8>, Error> {
    if table.kind != 3 || u64::from(offset) >= table.len {
        return Err(Error::Invalid);
    }
    let end = table.at.checked_add(table.len - 1).ok_or(Error::Invalid)?;
    if input.read(table.at, 1)? != [0] || input.read(end, 1)? != [0] {
        return Err(Error::Invalid);
    }
    let at = table.at.checked_add(u64::from(offset)).ok_or(Error::Invalid)?;
    input.name(at, table.len - u64::from(offset))
}

pub fn record(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    index: u64,
) -> Result<elf::Section, Error> {
    let section = raw(input, h, layout, index)?;
    let mut record = section.record;
    if h.names_section == 0 {
        if section.name != 0 {
            return Err(Error::Invalid);
        }
        return Ok(record);
    }
    let names = raw(input, h, layout, h.names_section)?.record;
    record.name = name(input, &names, section.name)?;
    Ok(record)
}

pub fn page(total: u64, first: u64, count: u32) -> Result<u64, Error> {
    if count > 256 {
        return Err(Error::NoSpace);
    }
    if first > total {
        return Err(Error::Invalid);
    }
    Ok(first.saturating_add(u64::from(count)).min(total))
}

pub fn budget(used: &mut usize, record: usize) -> Result<(), Error> {
    *used = used.checked_add(record).ok_or(Error::NoSpace)?;
    (*used <= 1_048_576).then_some(()).ok_or(Error::NoSpace)
}

pub fn records(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    query: &elf::Page,
) -> Result<elf::Sections, Error> {
    let end = page(h.section_count, query.first, query.count)?;
    let mut items = Vec::new();
    let mut used = 20;
    for index in query.first..end {
        let record = record(input, h, layout, index)?;
        budget(&mut used, 72 + record.name.len())?;
        items.push(record);
    }
    Ok(elf::Sections { revision: h.revision, total: h.section_count, items })
}
