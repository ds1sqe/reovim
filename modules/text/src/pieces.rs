//! Retained byte ranges share the baseline and inserted patch payloads.

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::mem::size_of;

use reovim_kernel_interface::Error;

use crate::bytes;

#[derive(Clone)]
enum Data {
    Source,
    Inserted(Rc<Vec<u8>>),
}

#[derive(Clone)]
struct Piece {
    data: Data,
    at: u64,
    len: u64,
}

/// The forward insertion and inverse bytes belong to the same child.
pub struct Patch {
    at: u64,
    removed: Rc<Vec<u8>>,
    inserted: Rc<Vec<u8>>,
}

#[derive(Clone)]
pub struct Pieces {
    parts: Vec<Piece>,
    length: u64,
}

impl Pieces {
    pub fn new(length: u64) -> Self {
        Self {
            parts: alloc::vec![Piece {
                data: Data::Source,
                at: 0,
                len: length
            }],
            length,
        }
    }

    /// A text that needs no source: `bytes` alone.
    pub fn whole(bytes: Vec<u8>) -> Self {
        let length = bytes.len() as u64;
        let data = Data::Inserted(Rc::new(bytes));
        Self { parts: alloc::vec![Piece { data, at: 0, len: length }], length }
    }

    pub const fn slots(&self) -> usize {
        self.parts.capacity()
    }

    pub const fn snapshot_cost(&self) -> usize {
        self.parts.capacity() * size_of::<Piece>() + size_of::<Self>()
    }

    pub const fn len(&self) -> u64 {
        self.length
    }

    pub fn read(
        &self,
        at: u64,
        len: usize,
        mut source: impl FnMut(u64, usize) -> Result<Vec<u8>, Error>,
    ) -> Result<Vec<u8>, Error> {
        let end = at.checked_add(len as u64).ok_or(Error::Invalid)?;
        if end > self.length {
            return Err(Error::Invalid);
        }
        let mut result = Vec::with_capacity(len);
        let mut offset = 0;
        for piece in &self.parts {
            appended(piece, offset, at, end, &mut result, &mut source)?;
            offset += piece.len;
        }
        Ok(result)
    }

    pub fn replaced(
        &self,
        edits: Vec<bytes::Edit>,
        mut source: impl FnMut(u64, usize) -> Result<Vec<u8>, Error>,
    ) -> Result<(Self, Vec<Patch>), Error> {
        let mut next = self.clone();
        let mut patches = Vec::with_capacity(edits.len());
        for edit in edits {
            let len = usize::try_from(edit.len).map_err(|_| Error::NoSpace)?;
            let removed = Rc::new(next.read(edit.at, len, &mut source)?);
            let inserted = Rc::new(edit.bytes);
            let patch = Patch { at: edit.at, removed, inserted };
            next.apply(
                patch.at,
                patch.removed.len() as u64,
                patch.inserted.clone(),
            )?;
            patches.push(patch);
        }
        Ok((next, patches))
    }

    fn apply(
        &mut self,
        at: u64,
        len: u64,
        inserted: Rc<Vec<u8>>,
    ) -> Result<(), Error> {
        let end = at.checked_add(len).ok_or(Error::Invalid)?;
        if end > self.length {
            return Err(Error::Invalid);
        }
        let length = (self.length - len)
            .checked_add(inserted.len() as u64)
            .ok_or(Error::NoSpace)?;
        let mut parts = clipped(&self.parts, 0, at);
        if !inserted.is_empty() {
            let len = inserted.len() as u64;
            push_piece(
                &mut parts,
                Piece { data: Data::Inserted(inserted), at: 0, len },
            );
        }
        for piece in clipped(&self.parts, end, self.length) {
            push_piece(&mut parts, piece);
        }
        self.parts = parts;
        self.length = length;
        Ok(())
    }
}

fn clipped(parts: &[Piece], from: u64, to: u64) -> Vec<Piece> {
    let mut result = Vec::new();
    let mut offset = 0;
    for piece in parts {
        let start = from.max(offset);
        let end = to.min(offset + piece.len);
        if start < end {
            push_piece(
                &mut result,
                Piece {
                    data: piece.data.clone(),
                    at: piece.at + start - offset,
                    len: end - start,
                },
            );
        }
        offset += piece.len;
    }
    result
}

fn appended(
    piece: &Piece,
    offset: u64,
    from: u64,
    to: u64,
    out: &mut Vec<u8>,
    source: &mut impl FnMut(u64, usize) -> Result<Vec<u8>, Error>,
) -> Result<(), Error> {
    let start = from.max(offset);
    let end = to.min(offset + piece.len);
    if start >= end {
        return Ok(());
    }
    let at = piece.at + start - offset;
    let len = usize::try_from(end - start).map_err(|_| Error::NoSpace)?;
    let bytes = match &piece.data {
        Data::Source => source(at, len)?,
        Data::Inserted(bytes) => {
            let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
            bytes.get(at..at + len).ok_or(Error::Invalid)?.to_vec()
        }
    };
    out.extend(bytes);
    Ok(())
}

impl Patch {
    pub fn forward(&self, pieces: &mut Pieces) -> Result<(), Error> {
        pieces.apply(self.at, self.removed.len() as u64, self.inserted.clone())
    }

    pub fn backward(&self, pieces: &mut Pieces) -> Result<(), Error> {
        pieces.apply(self.at, self.inserted.len() as u64, self.removed.clone())
    }

    pub fn cost(&self) -> usize {
        self.removed.capacity()
            + self.inserted.capacity()
            + 2 * (size_of::<Vec<u8>>() + 2 * size_of::<usize>())
            + 4 * size_of::<Piece>()
    }
}

pub const fn initial_cost() -> usize {
    2 * size_of::<Piece>()
}

fn push_piece(parts: &mut Vec<Piece>, piece: Piece) {
    if let Some(last) = parts.last_mut()
        && last.at + last.len == piece.at
        && same(&last.data, &piece.data)
    {
        last.len += piece.len;
        return;
    }
    parts.push(piece);
}

fn same(a: &Data, b: &Data) -> bool {
    match (a, b) {
        (Data::Source, Data::Source) => true,
        (Data::Inserted(a), Data::Inserted(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}
