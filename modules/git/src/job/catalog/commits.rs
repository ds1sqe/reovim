//! Length-framed raw commit objects preserve the first message line exactly.

use super::{Failure, Held, Job, STEP, Step, Vec, parse, result};
use crate::job::blame::{number, offset, signed};
use reovim_kernel_interface::Error;

#[derive(PartialEq, Eq)]
enum Body {
    Headers,
    Summary,
    Done,
}

pub(super) struct Reading {
    pub end: usize,
    scan: usize,
    start: usize,
    phase: Body,
    author: bool,
    tree: bool,
    commit: result::Commit,
}

impl Reading {
    fn new(
        raw: &[u8],
        at: usize,
        expected: &result::Oid,
    ) -> Result<Self, Error> {
        let rest = raw.get(at..).ok_or(Error::Invalid)?;
        let split = rest
            .iter()
            .take(128)
            .position(|&b| b == b'\n')
            .ok_or(Error::Invalid)?;
        let fields: Vec<_> = rest[..split].split(|&b| b == b' ').collect();
        if fields.len() != 3 || fields[1] != b"commit" {
            return Err(Error::Invalid);
        }
        let id = parse::oid(fields[0])?;
        if &id != expected {
            return Err(Error::Invalid);
        }
        let length =
            usize::try_from(number(fields[2])?).map_err(|_| Error::NoSpace)?;
        let start = at.checked_add(split + 1).ok_or(Error::Invalid)?;
        let end = start.checked_add(length).ok_or(Error::Invalid)?;
        if raw.get(end) != Some(&b'\n') {
            return Err(Error::Invalid);
        }
        Ok(Self {
            end,
            scan: start,
            start,
            phase: Body::Headers,
            author: false,
            tree: false,
            commit: result::Commit {
                id,
                parents: Vec::new(),
                author: Vec::new(),
                time: 0,
                offset: 0,
                summary: Vec::new(),
            },
        })
    }

    fn step(&mut self, raw: &[u8], budget: &mut usize) -> Result<bool, Error> {
        scan(self, raw, budget)?;
        if self.phase == Body::Done {
            return Ok(true);
        }
        if self.scan != self.end {
            return Ok(false);
        }
        if self.phase == Body::Headers {
            return Err(Error::Invalid);
        }
        record(self, &raw[self.start..self.end])?;
        Ok(true)
    }

    fn finish(self) -> Result<result::Commit, Error> {
        if !self.author || !self.tree {
            return Err(Error::Invalid);
        }
        Ok(self.commit)
    }
}

fn scan(
    reading: &mut Reading,
    raw: &[u8],
    budget: &mut usize,
) -> Result<(), Error> {
    let before = reading.scan;
    let end = (reading.scan + *budget).min(reading.end);
    while reading.scan < end && reading.phase != Body::Done {
        let at = reading.scan;
        reading.scan += 1;
        if raw[at] != b'\n' {
            continue;
        }
        record(reading, &raw[reading.start..at])?;
        reading.start = at + 1;
    }
    *budget = budget.saturating_sub(reading.scan - before);
    Ok(())
}

fn author(commit: &mut result::Commit, value: &[u8]) -> Result<(), Error> {
    if value.len() > 16384 {
        return Err(Error::NoSpace);
    }
    let end = value.iter().rposition(|&b| b == b'>').ok_or(Error::Invalid)?;
    let email =
        value[..end].iter().rposition(|&b| b == b'<').ok_or(Error::Invalid)?;
    let name = value[..email].strip_suffix(b" ").ok_or(Error::Invalid)?;
    if name.len() > 1024 {
        return Err(Error::NoSpace);
    }
    let fields: Vec<_> = value[end + 1..].split(|&b| b == b' ').collect();
    if fields.len() != 3 || !fields[0].is_empty() {
        return Err(Error::Invalid);
    }
    commit.author = name.to_vec();
    commit.time = signed(fields[1])?;
    commit.offset = offset(fields[2])?;
    Ok(())
}

impl Job {
    pub(super) fn catalog_commits(
        &mut self,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let mut budget = STEP;
        while budget > 0 && matches!(self.catalog.step, Step::Commits) {
            self.catalog_commit_step(held, &mut budget)?;
        }
        Ok(())
    }

    fn catalog_commit_step(
        &mut self,
        held: &mut Held,
        budget: &mut usize,
    ) -> Result<(), Failure> {
        if self.catalog.reading.is_none() {
            *budget = budget.saturating_sub(128);
            return self.catalog_frame();
        }
        let reading = self.catalog.reading.as_mut().ok_or(Error::Invalid)?;
        if !reading.step(&self.raw, budget)? {
            return Ok(());
        }
        let reading = self.catalog.reading.take().ok_or(Error::Invalid)?;
        self.cursor = reading.end + 1;
        let commit = reading.finish()?;
        let fields = retained(&commit);
        held.claim(fields)?;
        held.vector(&mut self.catalog.commits, 1)?;
        self.catalog.fields += fields;
        let bytes = self.catalog.fields
            + self.catalog.commits.capacity()
                * core::mem::size_of::<result::Commit>();
        if bytes > 16 << 20 {
            return Err(Error::NoSpace.into());
        }
        self.catalog.commits.push(commit);
        Ok(())
    }

    fn catalog_frame(&mut self) -> Result<(), Failure> {
        let index = self.catalog.commits.len();
        if index == self.catalog.ids.len() && self.cursor != self.raw.len() {
            return Err(Error::Invalid.into());
        }
        if index == self.catalog.ids.len() {
            self.catalog.step = Step::Done;
            return Ok(());
        }
        self.catalog.reading = Some(Reading::new(
            &self.raw,
            self.cursor,
            &self.catalog.ids[index],
        )?);
        Ok(())
    }
}

fn retained(commit: &result::Commit) -> usize {
    commit.id.bytes.capacity()
        + commit.author.capacity()
        + commit.summary.capacity()
        + commit.parents.capacity() * core::mem::size_of::<result::Oid>()
        + commit.parents.iter().map(|p| p.bytes.capacity()).sum::<usize>()
}

fn record(reading: &mut Reading, row: &[u8]) -> Result<(), Error> {
    if reading.phase != Body::Headers {
        if row.len() > 4096 {
            return Err(Error::NoSpace);
        }
        reading.commit.summary = row.to_vec();
        reading.phase = Body::Done;
        return Ok(());
    }
    if row.is_empty() {
        reading.phase = Body::Summary;
        return Ok(());
    }
    if let Some(value) = row.strip_prefix(b"tree ") {
        if reading.tree
            || parse::oid(value)?.algorithm != reading.commit.id.algorithm
        {
            return Err(Error::Invalid);
        }
        reading.tree = true;
    }
    if let Some(value) = row.strip_prefix(b"parent ") {
        if reading.commit.parents.len() == 64 {
            return Err(Error::NoSpace);
        }
        let parent = parse::oid(value)?;
        if parent.algorithm != reading.commit.id.algorithm {
            return Err(Error::Invalid);
        }
        reading.commit.parents.push(parent);
    }
    if let Some(value) = row.strip_prefix(b"author ") {
        if reading.author {
            return Err(Error::Invalid);
        }
        author(&mut reading.commit, value)?;
        reading.author = true;
    }
    Ok(())
}
