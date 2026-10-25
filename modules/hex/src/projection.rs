//! Fixed-stride ASCII rows and original cell-span translation.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use reovim_kernel_interface::Error;
use reovim_text_api::{bytes, text};

const DIGITS: &[u8; 16] = b"0123456789abcdef";

pub const fn width(length: u64) -> usize {
    let last = length.saturating_sub(1);
    let digits = (64 - last.leading_zeros()).div_ceil(4);
    if digits < 8 { 8 } else { digits as usize }
}

pub fn row(at: u64, bytes: &[u8], width: usize) -> [u8; 76] {
    let mut row = [b' '; 76];
    for (i, cell) in row[..width].iter_mut().enumerate() {
        *cell = DIGITS[((at >> ((width - i - 1) * 4)) & 15) as usize];
    }
    row[width] = b':';
    for (i, byte) in bytes.iter().enumerate() {
        let hex = width + 2 + (i / 2) * 5 + (i % 2) * 2;
        row[hex] = DIGITS[usize::from(byte >> 4)];
        row[hex + 1] = DIGITS[usize::from(byte & 15)];
        row[width + 43 + i] = ascii(*byte);
    }
    row[width + 59] = b'\n';
    row
}

const fn ascii(byte: u8) -> u8 {
    if byte >= 0x20 && byte <= 0x7e { byte } else { b'.' }
}

#[derive(Clone, Copy, PartialEq)]
enum Lane {
    Hex,
    Ascii,
}

#[derive(Clone, Copy)]
struct Cell {
    at: u64,
    lane: Lane,
    low: bool,
}

fn cell(at: u64, length: u64) -> Result<Cell, Error> {
    let width = width(length) as u64;
    let row = at / (width + 60);
    let col = at % (width + 60);
    let (index, lane, low) = if (width + 43..width + 59).contains(&col) {
        (col - width - 43, Lane::Ascii, false)
    } else {
        let hex = col.checked_sub(width + 2).ok_or(Error::Invalid)?;
        if hex >= 39 || hex % 5 == 4 {
            return Err(Error::Invalid);
        }
        ((hex / 5) * 2 + (hex % 5) / 2, Lane::Hex, hex % 5 % 2 == 1)
    };
    let at = row
        .checked_mul(16)
        .and_then(|r| r.checked_add(index))
        .ok_or(Error::Invalid)?;
    if at >= length {
        return Err(Error::Invalid);
    }
    Ok(Cell { at, lane, low })
}

const fn nibble(byte: u8) -> Result<u8, Error> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(Error::Invalid),
    }
}

/// Only validated cells are fetched; the map holds the evolving candidate.
fn edit(
    candidate: &mut BTreeMap<u64, u8>,
    length: u64,
    edit: &text::Edit,
    read: &mut impl FnMut(u64) -> Result<u8, Error>,
) -> Result<(), Error> {
    if edit.len == 0 || edit.len != edit.text.len() as u64 {
        return Err(Error::Invalid);
    }
    let first = cell(edit.at, length)?;
    for (i, byte) in edit.text.bytes().enumerate() {
        let at = edit.at.checked_add(i as u64).ok_or(Error::Invalid)?;
        let cell = cell(at, length)?;
        if cell.lane != first.lane
            || at / (width(length) as u64 + 60)
                != edit.at / (width(length) as u64 + 60)
        {
            return Err(Error::Invalid);
        }
        changed(candidate, cell, byte, read)?;
    }
    Ok(())
}

fn changed(
    candidate: &mut BTreeMap<u64, u8>,
    cell: Cell,
    byte: u8,
    read: &mut impl FnMut(u64) -> Result<u8, Error>,
) -> Result<(), Error> {
    let value = match cell.lane {
        Lane::Ascii if (0x20..=0x7e).contains(&byte) => byte,
        Lane::Ascii => return Err(Error::Invalid),
        Lane::Hex => {
            let nibble = nibble(byte)?;
            let old = match candidate.get(&cell.at) {
                Some(old) => *old,
                None => read(cell.at)?,
            };
            if cell.low {
                (old & 0xf0) | nibble
            } else {
                (old & 0x0f) | (nibble << 4)
            }
        }
    };
    candidate.insert(cell.at, value);
    if candidate.len() > 65_536 {
        return Err(Error::NoSpace);
    }
    Ok(())
}

pub fn edits(
    length: u64,
    edits: &[text::Edit],
    mut read: impl FnMut(u64) -> Result<u8, Error>,
) -> Result<Vec<bytes::Edit>, Error> {
    let mut candidate = BTreeMap::new();
    for span in edits {
        edit(&mut candidate, length, span, &mut read)?;
    }
    let mut result: Vec<bytes::Edit> = Vec::new();
    for (at, byte) in candidate {
        append(&mut result, at, byte)?;
    }
    Ok(result)
}

fn append(
    edits: &mut Vec<bytes::Edit>,
    at: u64,
    byte: u8,
) -> Result<(), Error> {
    if let Some(last) = edits.last_mut().filter(|e| e.at + e.len == at) {
        last.bytes.push(byte);
        last.len += 1;
        return Ok(());
    }
    if edits.len() == 256 {
        return Err(Error::NoSpace);
    }
    edits.push(bytes::Edit { at, len: 1, bytes: vec![byte] });
    Ok(())
}

/// Refresh a cached prefix in place; bytes outside it remain unmaterialized.
pub fn patch(cache: &mut [u8], length: u64, at: u64, byte: u8) {
    let width = width(length) as u64;
    let row = (at / 16).saturating_mul(width + 60);
    let index = at % 16;
    let hex = width + 2 + (index / 2) * 5 + (index % 2) * 2;
    for (col, value) in [
        (hex, DIGITS[usize::from(byte >> 4)]),
        (hex + 1, DIGITS[usize::from(byte & 15)]),
        (width + 43 + index, ascii(byte)),
    ] {
        let slot = usize::try_from(row.saturating_add(col))
            .ok()
            .and_then(|offset| cache.get_mut(offset));
        if let Some(slot) = slot {
            *slot = value;
        }
    }
}
