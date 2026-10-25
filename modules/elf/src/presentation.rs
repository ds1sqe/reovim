//! Human-readable views of the same normalized records as the typed API.

use crate::{Part, elf, header::Layout, input::Input, sections, symbols};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use reovim_kernel_interface::{Error, Rd};
use reovim_sdk::encode;

fn append(out: &mut Vec<u8>, text: &str) -> Result<(), Error> {
    out.try_reserve(text.len()).map_err(|_| Error::NoSpace)?;
    out.extend_from_slice(text.as_bytes());
    Ok(())
}

fn name(bytes: &[u8]) -> Result<String, Error> {
    let mut out = String::new();
    for byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(*byte)),
            _ => write!(out, "\\x{byte:02x}").map_err(|_| Error::NoSpace)?,
        }
    }
    Ok(out)
}

fn header(out: &mut Vec<u8>, h: &elf::Header) -> Result<(), Error> {
    append(
        out,
        &format!(
            concat!(
                "ELF{} {}-endian revision={} bytes={}\n",
                "ident={:02x?}\nkind={} machine={} version={} entry={:#x}\n",
                "program_at={} program_size={} program_count={}\n",
                "sections_at={} section_size={} section_count={}\n",
                "names_section={} flags={:#x} header_size={}\n"
            ),
            if h.ident[4] == 2 { 64 } else { 32 },
            if h.ident[5] == 2 { "big" } else { "little" },
            h.revision,
            h.source_length,
            h.ident,
            h.kind,
            h.machine,
            h.version,
            h.entry,
            h.program_at,
            h.program_size,
            h.program_count,
            h.sections_at,
            h.section_size,
            h.section_count,
            h.names_section,
            h.flags,
            h.header_size,
        ),
    )
}

fn section(out: &mut Vec<u8>, s: &elf::Section) -> Result<(), Error> {
    append(
        out,
        &format!(
            concat!(
                "[{}] {} type={} flags={:#x} addr={:#x} at={:#x} ",
                "size={:#x} link={} info={} align={} entsize={}\n"
            ),
            s.index,
            name(&s.name)?,
            s.kind,
            s.flags,
            s.address,
            s.at,
            s.len,
            s.link,
            s.info,
            s.alignment,
            s.entry_size,
        ),
    )
}

fn symbol(out: &mut Vec<u8>, s: &elf::Symbol) -> Result<(), Error> {
    append(
        out,
        &format!(
            concat!(
                "{}: value={:#x} size={} info={:#x} other={:#x} ",
                "raw_section={} section={} {}\n"
            ),
            s.index,
            s.value,
            s.size,
            s.info,
            s.other,
            s.raw_section,
            s.section,
            name(&s.name)?,
        ),
    )
}

fn tables(
    out: &mut Vec<u8>,
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
) -> Result<(), Error> {
    for index in 0..h.section_count {
        let s = sections::record(input, h, layout, index)?;
        if matches!(s.kind, 2 | 11) {
            table(out, input, h, layout, &s)?;
        }
    }
    Ok(())
}

fn table(
    out: &mut Vec<u8>,
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    s: &elf::Section,
) -> Result<(), Error> {
    let table = symbols::table(input, h, layout, s.index)?;
    append(
        out,
        &format!(
            "Table [{}] {} symbols={}\n",
            s.index,
            name(&s.name)?,
            table.total
        ),
    )?;
    for index in 0..table.total {
        symbol(out, &symbols::record(input, h, layout, &table, index)?)?;
    }
    Ok(())
}

pub fn text(
    input: &Input<'_>,
    h: &elf::Header,
    layout: &Layout,
    part: Part,
    source: Rd,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    match part {
        Part::Source => return Ok(encode(&source)),
        Part::Header => header(&mut out, h)?,
        Part::Symbols => tables(&mut out, input, h, layout)?,
        Part::Root | Part::Sections => {
            if part == Part::Root {
                header(&mut out, h)?;
                append(&mut out, "Children: header sections symbols\n")?;
            }
            append(&mut out, "Sections:\n")?;
            for index in 0..h.section_count {
                section(&mut out, &sections::record(input, h, layout, index)?)?;
            }
        }
    }
    Ok(out)
}
