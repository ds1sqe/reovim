//! Byte identities from Git's NUL-framed porcelain and index protocols.

use alloc::{collections::BTreeMap, vec::Vec};
use reovim_git_api::result::{Entry, Head, Oid};
use reovim_kernel_interface::Error;

pub const PATH: usize = 4096;
pub const STATUS_BYTES: usize = 16 << 20;
pub const ENTRIES: usize = 65536;

pub fn path(value: &[u8]) -> Result<(), Error> {
    if value.len() > PATH {
        return Err(Error::NoSpace);
    }
    let invalid = value.is_empty()
        || value.contains(&0)
        || value
            .split(|b| *b == b'/')
            .any(|p| p.is_empty() || p == b"." || p == b"..");
    (!invalid).then_some(()).ok_or(Error::Invalid)
}

fn status_path(value: &[u8]) -> Result<(), Error> {
    if value.len() > PATH {
        return Err(Error::NoSpace);
    }
    // Git reports an untracked embedded repository as `directory/`.
    path(value.strip_suffix(b"/").unwrap_or(value))
}

pub fn oid(hex: &[u8]) -> Result<Oid, Error> {
    let algorithm = match hex.len() {
        40 => 1,
        64 => 2,
        _ => return Err(Error::Unsupported),
    };
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_chunks::<2>().0 {
        bytes.push((digit(pair[0])? << 4) | digit(pair[1])?);
    }
    Ok(Oid { algorithm, bytes })
}

const fn digit(byte: u8) -> Result<u8, Error> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(Error::Invalid),
    }
}

pub const fn absent() -> Oid {
    Oid { algorithm: 0, bytes: Vec::new() }
}

pub struct Status {
    pub(super) head: Head,
    pub(super) entries: BTreeMap<Vec<u8>, Entry>,
    original: Option<Entry>,
    bytes: usize,
    branch: bool,
    commit: bool,
}

impl Status {
    pub(super) const fn new() -> Self {
        Self {
            head: Head { reference: Vec::new(), commit: absent() },
            entries: BTreeMap::new(),
            original: None,
            bytes: 0,
            branch: false,
            commit: false,
        }
    }

    pub(super) fn record(&mut self, row: &[u8]) -> Result<(), Error> {
        if let Some(mut entry) = self.original.take() {
            path(row)?;
            entry.original = row.to_vec();
            return self.insert(entry);
        }
        match row.first() {
            Some(b'#') => self.header(row),
            Some(b'1' | b'2' | b'u') => self.tracked(row),
            Some(b'?') if row.starts_with(b"? ") => self.insert(Entry {
                path: row[2..].to_vec(),
                original: Vec::new(),
                index: b'?',
                worktree: b'?',
            }),
            _ => Err(Error::Invalid),
        }
    }

    fn header(&mut self, row: &[u8]) -> Result<(), Error> {
        if let Some(value) = row.strip_prefix(b"# branch.oid ") {
            return self.head_commit(value);
        }
        if let Some(value) = row.strip_prefix(b"# branch.head ") {
            return self.head_branch(value);
        }
        Ok(())
    }

    fn head_commit(&mut self, value: &[u8]) -> Result<(), Error> {
        if self.commit {
            return Err(Error::Invalid);
        }
        self.commit = true;
        self.head.commit =
            if value == b"(initial)" { absent() } else { oid(value)? };
        Ok(())
    }

    fn head_branch(&mut self, value: &[u8]) -> Result<(), Error> {
        if self.branch || value.is_empty() || value.contains(&b'\n') {
            return Err(Error::Invalid);
        }
        self.branch = true;
        if value != b"(detached)" {
            self.head.reference.extend_from_slice(b"refs/heads/");
            self.head.reference.extend_from_slice(value);
        }
        if self.head.reference.len() > 1024 {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn tracked(&mut self, row: &[u8]) -> Result<(), Error> {
        let count = match row[0] {
            b'1' => 8,
            b'2' => 9,
            b'u' => 10,
            _ => return Err(Error::Invalid),
        };
        let fields: Vec<_> = row.splitn(count + 1, |b| *b == b' ').collect();
        if fields.len() != count + 1 || fields[1].len() != 2 {
            return Err(Error::Invalid);
        }
        let entry = Entry {
            path: fields[count].to_vec(),
            original: Vec::new(),
            index: xy(fields[1][0])?,
            worktree: xy(fields[1][1])?,
        };
        path(&entry.path)?;
        if row[0] == b'2' {
            self.original = Some(entry);
            Ok(())
        } else {
            self.insert(entry)
        }
    }

    fn insert(&mut self, entry: Entry) -> Result<(), Error> {
        status_path(&entry.path)?;
        let bytes = entry.path.len() * 2 + entry.original.len() + 256;
        self.bytes = self.bytes.checked_add(bytes).ok_or(Error::NoSpace)?;
        if self.bytes > STATUS_BYTES || self.entries.len() >= ENTRIES {
            return Err(Error::NoSpace);
        }
        if self.entries.insert(entry.path.clone(), entry).is_some() {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<(), Error> {
        (self.original.is_none() && self.branch && self.commit)
            .then_some(())
            .ok_or(Error::Invalid)
    }
}

const fn xy(byte: u8) -> Result<u8, Error> {
    match byte {
        b'.' => Ok(b' '),
        b'M' | b'T' | b'A' | b'D' | b'R' | b'C' | b'U' => Ok(byte),
        _ => Err(Error::Invalid),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub(super) mode: u32,
    pub(super) oid: Oid,
    pub(super) stage: u8,
}

pub fn index(row: &[u8], expected: &[u8]) -> Result<Index, Error> {
    let tab = row.iter().position(|b| *b == b'\t').ok_or(Error::Invalid)?;
    if &row[tab + 1..] != expected {
        return Err(Error::Invalid);
    }
    let fields: Vec<_> = row[..tab].split(|b| *b == b' ').collect();
    if fields.len() != 3 || fields[0].len() != 6 || fields[2].len() != 1 {
        return Err(Error::Invalid);
    }
    let mode = fields[0].iter().try_fold(0_u32, |mode, byte| {
        if !(b'0'..=b'7').contains(byte) {
            return Err(Error::Invalid);
        }
        Ok(mode * 8 + u32::from(byte - b'0'))
    })?;
    let stage = fields[2][0].checked_sub(b'0').ok_or(Error::Invalid)?;
    if stage > 3 {
        return Err(Error::Invalid);
    }
    Ok(Index { mode, oid: oid(fields[1])?, stage })
}
