//! HEAD attribution of captured bytes; porcelain parsing yields every 16 KiB.

use super::{Failure, Held, Job, Phase, STEP, Vec, parse};
use reovim_git_api::result;
use reovim_kernel_interface::{Calls, Error};
use reovim_text_api::bytes;

pub(super) struct Blame {
    pub items: Vec<result::Line>,
    head: Vec<u8>,
    start: usize,
    scan: usize,
    line: Option<result::Line>,
    fields: usize,
    metadata: u8,
    synthetic: bool,
}

impl Blame {
    pub const fn new() -> Self {
        Self {
            items: Vec::new(),
            head: Vec::new(),
            start: 0,
            scan: 0,
            line: None,
            fields: 0,
            metadata: 0,
            synthetic: false,
        }
    }

    pub const fn retained(&self) -> usize {
        self.fields
            + self.items.capacity() * core::mem::size_of::<result::Line>()
    }

    fn record(&mut self, row: &[u8], held: &mut Held) -> Result<(), Error> {
        if row.starts_with(b"\t") {
            return self.finish_line(held);
        }
        if row.len() > 16384 {
            return Err(Error::NoSpace);
        }
        let Some(line) = &mut self.line else {
            self.line = Some(header(row, self.items.len() as u64)?);
            self.metadata = 0;
            return Ok(());
        };
        let Some(at) = row.iter().position(|b| *b == b' ') else {
            return Ok(()); // `boundary` has no value.
        };
        let (key, value) = (&row[..at], &row[at + 1..]);
        match key {
            b"author" => {
                line.author = bounded(value, 1024)?;
                self.metadata |= 1;
            }
            b"author-time" => {
                line.time = signed(value)?;
                self.metadata |= 2;
            }
            b"author-tz" => {
                line.offset = offset(value)?;
                self.metadata |= 4;
            }
            b"summary" => {
                line.summary = bounded(value, 4096)?;
                self.metadata |= 8;
            }
            b"filename" => {
                line.path = filename(value)?;
                self.metadata |= 16;
            }
            _ => {}
        }
        Ok(())
    }

    fn finish_line(&mut self, held: &mut Held) -> Result<(), Error> {
        let mut line = self.line.take().ok_or(Error::Invalid)?;
        if self.metadata != 31 {
            return Err(Error::Invalid);
        }
        if line.commit.bytes.iter().all(|&b| b == 0) {
            line.commit = parse::absent();
            line.original = line.line;
            line.author.clear();
            line.summary.clear();
            line.time = 0;
            line.offset = 0;
        }
        self.push(line, held)
    }

    fn push(
        &mut self,
        line: result::Line,
        held: &mut Held,
    ) -> Result<(), Error> {
        if self.items.len() == 87381 {
            return Err(Error::NoSpace);
        }
        let fields = line.path.capacity()
            + line.author.capacity()
            + line.summary.capacity()
            + line.commit.bytes.capacity();
        held.claim(fields)?;
        held.vector(&mut self.items, 1)?;
        self.fields += fields;
        if self.retained() > 16 << 20 {
            return Err(Error::NoSpace);
        }
        self.items.push(line);
        Ok(())
    }
}

impl Job {
    pub(super) fn blame(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<(), Failure> {
        match self.phase {
            Phase::BlameHead => self.blame_head(held, false),
            Phase::BlameTree => self.blame_tree(held),
            Phase::BlameRun => self.blame_run(held),
            Phase::BlameParse => self.blame_parse(held),
            Phase::BlameVerify => self.blame_verify(ctx, held),
            _ => Err(Error::Invalid.into()),
        }
    }

    fn blame_head(
        &mut self,
        held: &mut Held,
        verify: bool,
    ) -> Result<(), Failure> {
        let Some(identity) = self.command(
            &[b"rev-parse", b"--verify", b"-q", b"HEAD"],
            65,
            held,
            &[0, 1],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        if !verify {
            self.blame.head = identity;
            self.phase = Phase::BlameTree;
            return Ok(());
        }
        if identity != self.blame.head {
            return Err(Error::Busy.into());
        }
        self.phase = Phase::Done;
        Ok(())
    }

    fn blame_verify(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let (file, handle) = self.file.as_ref().ok_or(Error::Invalid)?;
        if bytes::Call(&mut &*ctx, *handle).snapshot()?.revision
            != file.expected
        {
            return Err(Error::Stale.into());
        }
        self.blame_head(held, true)
    }

    fn blame_synthetic(&mut self) {
        self.blame.synthetic = true;
        self.raw = core::mem::take(&mut self.new);
        self.phase = Phase::BlameParse;
    }

    fn blame_tree(&mut self, held: &mut Held) -> Result<(), Failure> {
        if self.blame.head.is_empty() {
            self.blame_synthetic();
            return Ok(());
        }
        let path = self.file.as_ref().ok_or(Error::Invalid)?.0.path.clone();
        let identity =
            self.blame.head.strip_suffix(b"\n").ok_or(Error::Invalid)?.to_vec();
        let Some(tree) = self.command(
            &[b"ls-tree", b"-z", &identity, b"--", &path],
            8192,
            held,
            &[0],
            "GitFailed",
        )?
        else {
            return Ok(());
        };
        if !tree.is_empty() || !self.index.is_empty() {
            self.phase = Phase::BlameRun;
            return Ok(());
        }
        self.blame_synthetic();
        Ok(())
    }

    fn blame_run(&mut self, held: &mut Held) -> Result<(), Failure> {
        let path = self.file.as_ref().ok_or(Error::Invalid)?.0.path.clone();
        let starting = self.run.is_none();
        let out = self.command(
            &[
                b"blame",
                b"--line-porcelain",
                b"--no-textconv",
                b"--contents",
                b"-",
                b"--",
                &path,
            ],
            16 << 20,
            held,
            &[0],
            "GitFailed",
        )?;
        if starting {
            self.run
                .as_mut()
                .ok_or(Error::Invalid)?
                .input(core::mem::take(&mut self.new));
        }
        if let Some(out) = out {
            self.raw = out;
            self.phase = Phase::BlameParse;
        }
        Ok(())
    }

    fn blame_parse(&mut self, held: &mut Held) -> Result<(), Failure> {
        parse_step(self, held)?;
        if self.blame.scan != self.raw.len() {
            return Ok(());
        }
        if self.blame.start != self.raw.len() {
            self.blame_row(self.raw.len(), held)?;
        }
        if self.blame.line.is_some() {
            return Err(Error::Invalid.into());
        }
        self.phase = Phase::BlameVerify;
        Ok(())
    }

    fn blame_row(
        &mut self,
        end: usize,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let row = &self.raw[self.blame.start..end];
        if self.blame.synthetic {
            let line = self.blame.items.len() as u64;
            let path = self.file.as_ref().ok_or(Error::Invalid)?.0.path.clone();
            self.blame.push(
                result::Line {
                    line,
                    original: line,
                    commit: parse::absent(),
                    path,
                    author: Vec::new(),
                    time: 0,
                    offset: 0,
                    summary: Vec::new(),
                },
                held,
            )?;
            return Ok(());
        }
        self.blame.record(row, held)?;
        Ok(())
    }
}

pub(super) fn number(bytes: &[u8]) -> Result<u64, Error> {
    if bytes.is_empty() {
        return Err(Error::Invalid);
    }
    bytes.iter().try_fold(0_u64, |n, b| {
        if !b.is_ascii_digit() {
            return Err(Error::Invalid);
        }
        n.checked_mul(10)
            .and_then(|n| n.checked_add(u64::from(b - b'0')))
            .ok_or(Error::Invalid)
    })
}

pub(super) fn signed(bytes: &[u8]) -> Result<i64, Error> {
    core::str::from_utf8(bytes)
        .map_err(|_| Error::Invalid)?
        .parse()
        .map_err(|_| Error::Invalid)
}

pub(super) fn offset(bytes: &[u8]) -> Result<i64, Error> {
    if bytes.len() != 5 || !matches!(bytes[0], b'+' | b'-') {
        return Err(Error::Invalid);
    }
    let hours = number(&bytes[1..3])?;
    let minutes = number(&bytes[3..])?;
    if hours > 23 || minutes > 59 {
        return Err(Error::Invalid);
    }
    let offset =
        i64::try_from(hours * 60 + minutes).map_err(|_| Error::Invalid)?;
    Ok(if bytes[0] == b'-' { -offset } else { offset })
}

fn bounded(bytes: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    if bytes.len() > limit {
        return Err(Error::NoSpace);
    }
    Ok(bytes.to_vec())
}

fn filename(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    if !bytes.starts_with(b"\"") {
        parse::path(bytes)?;
        return Ok(bytes.to_vec());
    }
    let bytes = bytes
        .strip_prefix(b"\"")
        .and_then(|s| s.strip_suffix(b"\""))
        .ok_or(Error::Invalid)?;
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        at += 1;
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        let escaped = *bytes.get(at).ok_or(Error::Invalid)?;
        at += 1;
        if matches!(escaped, b'0'..=b'3') {
            let tail = bytes.get(at..at + 2).ok_or(Error::Invalid)?;
            out.push(octal(escaped, tail)?);
            at += 2;
            continue;
        }
        out.push(match escaped {
            b'a' => 7,
            b'b' => 8,
            b't' => 9,
            b'n' => 10,
            b'v' => 11,
            b'f' => 12,
            b'r' => 13,
            b'\\' | b'"' => escaped,
            _ => return Err(Error::Invalid),
        });
    }
    parse::path(&out)?;
    Ok(out)
}

fn octal(first: u8, tail: &[u8]) -> Result<u8, Error> {
    if tail.iter().any(|b| !matches!(b, b'0'..=b'7')) {
        return Err(Error::Invalid);
    }
    Ok((first - b'0') * 64 + (tail[0] - b'0') * 8 + (tail[1] - b'0'))
}

fn header(row: &[u8], expected: u64) -> Result<result::Line, Error> {
    let fields: Vec<_> = row.split(|b| *b == b' ').collect();
    if !(3..=4).contains(&fields.len()) {
        return Err(Error::Invalid);
    }
    let commit = parse::oid(fields[0])?;
    let original = number(fields[1])?.checked_sub(1).ok_or(Error::Invalid)?;
    let line = number(fields[2])?.checked_sub(1).ok_or(Error::Invalid)?;
    if line != expected {
        return Err(Error::Invalid);
    }
    Ok(result::Line {
        line,
        original,
        commit,
        path: Vec::new(),
        author: Vec::new(),
        time: 0,
        offset: 0,
        summary: Vec::new(),
    })
}

fn parse_step(job: &mut Job, held: &mut Held) -> Result<(), Failure> {
    let end = (job.blame.scan + STEP).min(job.raw.len());
    while job.blame.scan < end {
        let at = job.blame.scan;
        job.blame.scan += 1;
        if job.raw[at] != b'\n' {
            continue;
        }
        job.blame_row(at, held)?;
        job.blame.start = at + 1;
    }
    Ok(())
}
