//! Index identities bracket immutable blob capture; no work-file bytes enter.

use super::{Failure, Held, INPUT, Job, Phase, Vec, parse};
use reovim_kernel_interface::Error;

impl Job {
    pub(super) fn file(&mut self, held: &mut Held) -> Result<(), Failure> {
        match self.phase {
            Phase::Index => self.index(held, false),
            Phase::Verify => self.index(held, true),
            Phase::Attributes => self.attributes(held),
            Phase::Config => self.config(held),
            Phase::Blob => self.blob(held),
            _ => Err(Error::Invalid.into()),
        }
    }

    fn index(&mut self, held: &mut Held, verify: bool) -> Result<(), Failure> {
        let path = self.file.as_ref().ok_or(Error::Invalid)?.0.path.clone();
        let args: &[&[u8]] = &[b"ls-files", b"--stage", b"-z", b"--", &path];
        let Some(out) = self.command(args, 65536, held, &[0], "GitFailed")?
        else {
            return Ok(());
        };
        let entries = entries(&out, &path)?;
        if verify {
            return self.verified(&entries, held);
        }
        if entries.iter().any(|e| e.stage != 0) {
            return Err(named("Unmerged"));
        }
        if entries.iter().any(|e| !matches!(e.mode, 0o100_644 | 0o100_755)) {
            return Err(Error::Unsupported.into());
        }
        self.index = entries;
        self.phase = Phase::Attributes;
        Ok(())
    }

    pub(super) fn verified(
        &mut self,
        entries: &[parse::Index],
        held: &mut Held,
    ) -> Result<(), Failure> {
        if entries == self.index {
            // Line tables, edit trace, reversed edits and typed hunk metadata.
            held.claim(14 << 20)?;
            self.phase = Phase::OldLines;
            return Ok(());
        }
        self.churn += 1;
        if self.churn == 3 {
            return Err(Error::Busy.into());
        }
        self.phase = Phase::Index;
        Ok(())
    }

    fn attributes(&mut self, held: &mut Held) -> Result<(), Failure> {
        let path = self.file.as_ref().ok_or(Error::Invalid)?.0.path.clone();
        let args: &[&[u8]] = &[
            b"check-attr",
            b"-z",
            b"filter",
            b"working-tree-encoding",
            b"text",
            b"eol",
            b"ident",
            b"diff",
            b"--",
            &path,
        ];
        let Some(out) = self.command(args, 65536, held, &[0], "GitFailed")?
        else {
            return Ok(());
        };
        attributes(&out, &path)?;
        self.phase = Phase::Config;
        Ok(())
    }

    fn config(&mut self, held: &mut Held) -> Result<(), Failure> {
        let args: &[&[u8]] = &[
            b"config",
            b"--null",
            b"--get-regexp",
            b"^core\\.(autocrlf|eol)$",
        ];
        let Some(out) = self.command(args, 4096, held, &[0, 1], "GitFailed")?
        else {
            return Ok(());
        };
        config(&out)?;
        self.phase = Phase::Capture;
        Ok(())
    }

    fn blob(&mut self, held: &mut Held) -> Result<(), Failure> {
        let Some(entry) = self.index.first() else {
            self.old.clear();
            self.phase = Phase::Verify;
            return Ok(());
        };
        let oid = hex(&entry.oid.bytes);
        let args: &[&[u8]] = &[b"cat-file", b"blob", &oid];
        let Some(out) = self.command(args, INPUT, held, &[0], "GitFailed")?
        else {
            return Ok(());
        };
        self.old = out;
        self.phase = Phase::Verify;
        Ok(())
    }
}

pub(super) fn entries(
    bytes: &[u8],
    path: &[u8],
) -> Result<Vec<parse::Index>, Error> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(Error::Invalid);
    }
    let mut entries = Vec::new();
    for row in bytes[..bytes.len() - 1].split(|b| *b == 0) {
        if entries.len() >= 3 {
            return Err(Error::Invalid);
        }
        let entry = parse::index(row, path)?;
        if entries.iter().any(|old: &parse::Index| old.stage == entry.stage) {
            return Err(Error::Invalid);
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn attributes(bytes: &[u8], path: &[u8]) -> Result<(), Failure> {
    if bytes.last() != Some(&0) {
        return Err(Error::Invalid.into());
    }
    let fields: Vec<_> = bytes[..bytes.len() - 1].split(|b| *b == 0).collect();
    if fields.len() != 18 {
        return Err(Error::Invalid.into());
    }
    for triple in fields.as_chunks::<3>().0 {
        if triple[0] != path {
            return Err(Error::Invalid.into());
        }
        attribute(triple[1], triple[2])?;
    }
    Ok(())
}

fn attribute(key: &[u8], value: &[u8]) -> Result<(), Failure> {
    if key == b"diff" {
        return if value == b"unset" { Err(named("Binary")) } else { Ok(()) };
    }
    if value != b"unspecified" && value != b"unset" {
        return Err(Error::Unsupported.into());
    }
    Ok(())
}

fn config(bytes: &[u8]) -> Result<(), Error> {
    if bytes.is_empty() {
        return Ok(());
    }
    if bytes.last() != Some(&0) {
        return Err(Error::Invalid);
    }
    for row in bytes[..bytes.len() - 1].split(|b| *b == 0) {
        let split =
            row.iter().position(|b| *b == b'\n').ok_or(Error::Invalid)?;
        let (key, value) = (&row[..split], &row[split + 1..]);
        let value = value.to_ascii_lowercase();
        let allowed = match key {
            b"core.autocrlf" => {
                [b"false".as_slice(), b"no", b"off", b"0"].contains(&&*value)
            }
            b"core.eol" => value == b"lf" || value == b"native",
            _ => false,
        };
        if !allowed {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|byte| {
            let digits = b"0123456789abcdef";
            [digits[usize::from(byte >> 4)], digits[usize::from(byte & 15)]]
        })
        .collect()
}

fn named(name: &str) -> Failure {
    Failure { name: name.into(), detail: Vec::new() }
}
