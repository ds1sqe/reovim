//! One set of change spans owns both typed hunks and streamed patch payload.

use alloc::{format, vec::Vec};
use reovim_git_api::result::Hunk;
use reovim_kernel_interface::Error;

use crate::{align::Edit, lines::Lines, memory::Held};

pub const PATCH: usize = 16 << 20;

pub struct Patch {
    pub(super) hunks: Vec<Hunk>,
    pub(super) bytes: Vec<u8>,
    edit: usize,
    x: usize,
    y: usize,
    changed: Option<(usize, usize)>,
    grouped: bool,
    hunk: usize,
    line: usize,
    side: usize,
    at: usize,
    prefixed: bool,
    header: bool,
}

impl Patch {
    pub(super) const fn new() -> Self {
        Self {
            hunks: Vec::new(),
            bytes: Vec::new(),
            edit: 0,
            x: 0,
            y: 0,
            changed: None,
            grouped: false,
            hunk: 0,
            line: 0,
            side: 0,
            at: 0,
            prefixed: false,
            header: false,
        }
    }

    pub(super) fn group(
        &mut self,
        edits: &[Edit],
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        budget: &mut usize,
        held: &mut Held,
    ) -> Result<bool, Error> {
        while self.edit < edits.len() && *budget > 0 {
            let edit = edits[edits.len() - 1 - self.edit];
            self.edit += 1;
            *budget -= 1;
            self.change(edit, old, new, held)?;
        }
        if self.edit == edits.len() && !self.grouped {
            self.finish(old, new, held)?;
            self.grouped = true;
        }
        Ok(self.grouped)
    }

    fn change(
        &mut self,
        edit: Edit,
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        held: &mut Held,
    ) -> Result<(), Error> {
        if edit == Edit::Equal {
            self.finish(old, new, held)?;
        } else {
            self.changed.get_or_insert((self.x, self.y));
        }
        self.x += usize::from(edit != Edit::Insert);
        self.y += usize::from(edit != Edit::Delete);
        Ok(())
    }

    fn finish(
        &mut self,
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        held: &mut Held,
    ) -> Result<(), Error> {
        let Some((x, y)) = self.changed.take() else { return Ok(()) };
        held.bounded(&mut self.hunks, 1, 16384)?;
        let index_at = old.1.at(x, old.0.len());
        let buffer_at = new.1.at(y, new.0.len());
        self.hunks.push(Hunk {
            id: self.hunks.len() as u64 + 1,
            index_line: x as u64,
            index_lines: (self.x - x) as u64,
            buffer_line: y as u64,
            buffer_lines: (self.y - y) as u64,
            index_at: index_at as u64,
            index_len: (old.1.at(self.x, old.0.len()) - index_at) as u64,
            buffer_at: buffer_at as u64,
            buffer_len: (new.1.at(self.y, new.0.len()) - buffer_at) as u64,
        });
        Ok(())
    }

    pub(super) fn render(
        &mut self,
        path: &[u8],
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        budget: &mut usize,
        held: &mut Held,
    ) -> Result<bool, Error> {
        if !self.header && !self.hunks.is_empty() {
            self.heading(path, held)?;
            self.header = true;
            return Ok(false);
        }
        while self.hunk < self.hunks.len() && *budget > 0 {
            self.part(old, new, budget, held)?;
        }
        Ok(self.hunk == self.hunks.len())
    }

    fn heading(&mut self, path: &[u8], held: &mut Held) -> Result<(), Error> {
        let a = quoted(b"a/", path);
        let b = quoted(b"b/", path);
        let mut append = |bytes: &[u8]| self.append(bytes, held);
        append(b"diff --git ")?;
        append(&a)?;
        append(b" ")?;
        append(&b)?;
        append(b"\n--- ")?;
        append(&a)?;
        if path.contains(&b' ') && a.first() != Some(&b'"') {
            append(b"\t")?;
        }
        append(b"\n+++ ")?;
        append(&b)?;
        if path.contains(&b' ') && b.first() != Some(&b'"') {
            append(b"\t")?;
        }
        append(b"\n")
    }

    fn part(
        &mut self,
        old: (&[u8], &Lines),
        new: (&[u8], &Lines),
        budget: &mut usize,
        held: &mut Held,
    ) -> Result<(), Error> {
        let hunk = &self.hunks[self.hunk];
        if self.side == 0 {
            let heading = format!(
                "@@ -{} +{} @@\n",
                range(hunk.index_line, hunk.index_lines),
                range(hunk.buffer_line, hunk.buffer_lines),
            );
            self.append(heading.as_bytes(), held)?;
            self.side = 1;
        }
        let hunk = &self.hunks[self.hunk];
        let (data, lines, first, count, prefix) = if self.side == 1 {
            (old.0, old.1, hunk.index_line, hunk.index_lines, b'-')
        } else {
            (new.0, new.1, hunk.buffer_line, hunk.buffer_lines, b'+')
        };
        if self.line < usize::try_from(count).map_err(|_| Error::Invalid)? {
            let line = lines.items[usize::try_from(first)
                .map_err(|_| Error::Invalid)?
                + self.line];
            return self.payload(
                &data[line.start..line.end],
                prefix,
                budget,
                held,
            );
        }
        self.line = 0;
        self.side += 1;
        if self.side == 3 {
            self.side = 0;
            self.hunk += 1;
        }
        *budget -= 1;
        Ok(())
    }

    fn payload(
        &mut self,
        line: &[u8],
        prefix: u8,
        budget: &mut usize,
        held: &mut Held,
    ) -> Result<(), Error> {
        if !self.prefixed {
            self.append(&[prefix], held)?;
            self.prefixed = true;
        }
        let take = (line.len() - self.at).min(*budget);
        self.append(&line[self.at..self.at + take], held)?;
        *budget -= take;
        self.at += take;
        if self.at == line.len() {
            self.terminate_line(line, held)?;
            self.at = 0;
            self.line += 1;
            self.prefixed = false;
        }
        Ok(())
    }

    fn terminate_line(
        &mut self,
        line: &[u8],
        held: &mut Held,
    ) -> Result<(), Error> {
        if line.last() != Some(&b'\n') {
            self.append(b"\n\\ No newline at end of file\n", held)?;
        }
        Ok(())
    }

    fn append(&mut self, bytes: &[u8], held: &mut Held) -> Result<(), Error> {
        held.bounded(&mut self.bytes, bytes.len(), PATCH)?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}

fn range(at: u64, count: u64) -> alloc::string::String {
    match count {
        0 => format!("{at},0"),
        1 => format!("{}", at + 1),
        _ => format!("{},{}", at + 1, count),
    }
}

pub fn quoted(prefix: &[u8], path: &[u8]) -> Vec<u8> {
    let escaped =
        path.iter().any(|b| *b < 32 || *b >= 127 || b"\"\\".contains(b));
    let mut out = Vec::new();
    if escaped {
        out.push(b'"');
    }
    out.extend_from_slice(prefix);
    for byte in path {
        match *byte {
            7 => out.extend_from_slice(b"\\a"),
            8 => out.extend_from_slice(b"\\b"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            11 => out.extend_from_slice(b"\\v"),
            12 => out.extend_from_slice(b"\\f"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'"' | b'\\' => {
                out.push(b'\\');
                out.push(*byte);
            }
            32..=126 => out.push(*byte),
            _ => out.extend_from_slice(format!("\\{byte:03o}").as_bytes()),
        }
    }
    if escaped {
        out.push(b'"');
    }
    out
}
