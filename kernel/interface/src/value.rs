//! The one value encoding a declared type describes. `fits` is the
//! Kernel's input and output checks and the shape a wire endpoint encodes.

use alloc::vec::Vec;

use crate::decl::{Field, Ty};
use crate::{Error, Rd};

/// `true` when `bytes` is exactly one value of `ty`.
#[must_use]
pub fn fits(bytes: &[u8], ty: &Ty) -> bool {
    take(bytes, ty, 0, &mut |_| {}) == Some(bytes.len())
}

/// Translate resource identities in exactly one declared value.
///
/// Only `Rd` fields are translated; integers and byte blobs stay opaque.
/// The reserved `Rd::NONE` stays unchanged without invoking the translator.
/// Neither invalid input nor a failed translation changes `bytes`.
///
/// ```
/// use reovim_kernel_interface::{Rd, Ty, value};
/// let mut bytes = 7_u64.to_le_bytes();
/// value::map_rds(&mut bytes, &Ty::Rd, |rd| Ok(Rd(rd.0 + 1))).unwrap();
/// assert_eq!(u64::from_le_bytes(bytes), 8);
/// ```
///
/// # Errors
/// Invalid unless the bytes fit `ty`; otherwise the translator's error.
pub fn map_rds(
    bytes: &mut [u8],
    ty: &Ty,
    mut map: impl FnMut(Rd) -> Result<Rd, Error>,
) -> Result<(), Error> {
    let mut offsets = Vec::new();
    let size = take(bytes, ty, 0, &mut |at| offsets.push(at));
    if size != Some(bytes.len()) {
        return Err(Error::Invalid);
    }
    let mapped = offsets
        .into_iter()
        .map(|at| {
            let raw =
                bytes[at..at + 8].try_into().map_err(|_| Error::Invalid)?;
            let rd = Rd(u64::from_le_bytes(raw));
            let mapped = if rd == Rd::NONE { rd } else { map(rd)? };
            Ok((at, mapped))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    for (at, rd) in mapped {
        bytes[at..at + 8].copy_from_slice(&rd.0.to_le_bytes());
    }
    Ok(())
}

/// Bytes one value of `ty` occupies at the front of `bytes`, if valid.
fn take(
    bytes: &[u8],
    ty: &Ty,
    base: usize,
    visit: &mut impl FnMut(usize),
) -> Option<usize> {
    match ty {
        Ty::Unit => Some(0),
        Ty::Bool => take_bool(bytes),
        Ty::U8 => fixed(bytes, 1),
        Ty::U32 => fixed(bytes, 4),
        Ty::U64 | Ty::I64 | Ty::F64 => fixed(bytes, 8),
        Ty::Rd => {
            fixed(bytes, 8)?;
            visit(base);
            Some(8)
        }
        Ty::Bytes(max) => take_blob(bytes, *max, false),
        // A `Rest` is a `Utf8` with a tag of its own: one value of
        // either is the same bytes, bound and UTF-8 check included.
        Ty::Utf8(max) | Ty::Rest(max) => take_blob(bytes, *max, true),
        Ty::Record(_, fields) => take_record(bytes, fields, base, visit),
        Ty::Sequence(max, item) => {
            take_items(bytes, *max, item, true, base, visit)
        }
        Ty::Array(n, item) => take_items(bytes, *n, item, false, base, visit),
        Ty::Choice(_, fields) => take_choice(bytes, fields, base, visit),
    }
}

fn fixed(bytes: &[u8], len: usize) -> Option<usize> {
    (bytes.len() >= len).then_some(len)
}

fn take_bool(bytes: &[u8]) -> Option<usize> {
    matches!(bytes.first(), Some(0 | 1)).then_some(1)
}

fn take_u32(bytes: &[u8]) -> Option<u32> {
    let head: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(head))
}

fn take_blob(bytes: &[u8], max: u32, utf8: bool) -> Option<usize> {
    let len = take_u32(bytes)?;
    if len > max {
        return None;
    }
    let len = len as usize;
    let body = bytes.get(4..4 + len)?;
    if utf8 && core::str::from_utf8(body).is_err() {
        return None;
    }
    Some(4 + len)
}

fn take_record(
    bytes: &[u8],
    fields: &[Field],
    base: usize,
    visit: &mut impl FnMut(usize),
) -> Option<usize> {
    let mut at = 0;
    for field in fields {
        at += take(bytes.get(at..)?, &field.ty, base + at, visit)?;
    }
    Some(at)
}

fn take_items(
    bytes: &[u8],
    count: u32,
    item: &Ty,
    counted: bool,
    base: usize,
    visit: &mut impl FnMut(usize),
) -> Option<usize> {
    let (mut at, n) = if counted {
        let n = take_u32(bytes)?;
        if n > count {
            return None;
        }
        (4, n)
    } else {
        (0, count)
    };
    for _ in 0..n {
        at += take(bytes.get(at..)?, item, base + at, visit)?;
    }
    Some(at)
}

fn take_choice(
    bytes: &[u8],
    fields: &[Field],
    base: usize,
    visit: &mut impl FnMut(usize),
) -> Option<usize> {
    let tag = usize::from(*bytes.first()?);
    let field = fields.get(tag)?;
    Some(1 + take(bytes.get(1..)?, &field.ty, base + 1, visit)?)
}
