//! Reader-driven native queries and guarded Buffer capture.

use alloc::{rc::Rc, vec::Vec};
use reovim_git_api::{repository::File, result};
use reovim_kernel_interface::{Calls, Error, Handle, process::Processes};
use reovim_text_api::bytes;

use crate::{
    align::Align,
    lines::Lines,
    memory::Held,
    parse,
    patch::{self, Patch},
    run::{Failure, Run},
};

mod action;
mod file;
pub use action::Action;
mod status;

const INPUT: usize = 8 << 20;
const STEP: usize = 16384;

#[derive(Clone, Copy, Debug)]
enum Phase {
    Discover,
    Status,
    ParseStatus,
    Head,
    StatusPages,
    Index,
    Attributes,
    Config,
    Capture,
    Blob,
    Verify,
    OldLines,
    NewLines,
    Align,
    Group,
    Render,
    Done,
}

pub struct Snapshot {
    pub index: Vec<parse::Index>,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

pub enum Work {
    Query(Job),
    Action(Action),
}

impl Work {
    pub fn step(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        match self {
            Self::Query(job) => job.step(ctx, held),
            Self::Action(action) => action.step(ctx, held),
        }
    }

    pub fn finish(self) -> Answer {
        match self {
            Self::Query(job) => job.finish(),
            Self::Action(action) => action.finish(),
        }
    }
}

pub enum Answer {
    Status {
        head: result::Head,
        items: Vec<result::Entry>,
        text: Vec<u8>,
        retained: usize,
    },
    Mutation {
        revision: u64,
    },
    File {
        snapshot: Rc<Snapshot>,
        hunks: Vec<result::Hunk>,
        patch: Vec<u8>,
    },
}

impl Answer {
    pub(super) const fn revision(&self, current: u64) -> u64 {
        match self {
            Self::Mutation { revision } => *revision,
            _ => current,
        }
    }

    pub(super) fn retained(&self) -> usize {
        match self {
            Self::Status { retained, .. } => *retained,
            Self::Mutation { .. } => 0,
            Self::File { snapshot, hunks, patch } => {
                hunks.capacity() * core::mem::size_of::<result::Hunk>()
                    + patch.capacity()
                    + snapshot.old.capacity()
                    + snapshot.new.capacity()
                    + snapshot.index.capacity()
                        * core::mem::size_of::<parse::Index>()
            }
        }
    }

    pub(super) fn text(&self) -> &[u8] {
        match self {
            Self::Status { text, .. } => text,
            Self::File { patch, .. } => patch,
            Self::Mutation { .. } => b"",
        }
    }
}

pub struct Job {
    service: Rc<dyn Processes>,
    cwd: Vec<u8>,
    pub(super) file: Option<(File, Handle)>,
    phase: Phase,
    run: Option<Run>,
    raw: Vec<u8>,
    cursor: usize,
    status: parse::Status,
    entries: Vec<result::Entry>,
    text: Vec<u8>,
    status_fields: usize,
    index: Vec<parse::Index>,
    churn: usize,
    length: usize,
    captured: bool,
    old: Vec<u8>,
    new: Vec<u8>,
    old_lines: Lines,
    new_lines: Lines,
    align: Align,
    patch: Patch,
}

impl Job {
    pub(super) fn new(
        service: Rc<dyn Processes>,
        cwd: Vec<u8>,
        file: Option<(File, Handle)>,
    ) -> Self {
        Self {
            service,
            cwd,
            file,
            phase: Phase::Discover,
            run: None,
            raw: Vec::new(),
            cursor: 0,
            status: parse::Status::new(),
            entries: Vec::new(),
            text: Vec::new(),
            status_fields: 0,
            index: Vec::new(),
            churn: 0,
            length: 0,
            captured: false,
            old: Vec::new(),
            new: Vec::new(),
            old_lines: Lines::new(),
            new_lines: Lines::new(),
            align: Align::new(),
            patch: Patch::new(),
        }
    }

    pub(super) fn step(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        match self.phase {
            Phase::Discover => self.discover(held)?,
            Phase::Status
            | Phase::ParseStatus
            | Phase::Head
            | Phase::StatusPages => self.status(held)?,
            Phase::Index
            | Phase::Attributes
            | Phase::Config
            | Phase::Blob
            | Phase::Verify => self.file(held)?,
            Phase::Capture => self.capture(ctx, held)?,
            Phase::OldLines
            | Phase::NewLines
            | Phase::Align
            | Phase::Group
            | Phase::Render => self.compare(held)?,
            Phase::Done => return Ok(true),
        }
        Ok(matches!(self.phase, Phase::Done))
    }

    fn discover(&mut self, held: &mut Held) -> Result<(), Failure> {
        let args = [
            b"rev-parse".as_slice(),
            b"--is-inside-work-tree",
            b"--is-bare-repository",
            b"--show-prefix",
            b"--show-object-format=storage",
        ];
        let Some(out) =
            self.command(&args, 4096, held, &[0], "NotRepository")?
        else {
            return Ok(());
        };
        validate_repository(&out)?;
        self.phase =
            if self.file.is_some() { Phase::Index } else { Phase::Status };
        Ok(())
    }

    fn command(
        &mut self,
        args: &[&[u8]],
        limit: usize,
        held: &mut Held,
        allowed: &[i64],
        failure: &str,
    ) -> Result<Option<Vec<u8>>, Failure> {
        let Some(run) = &mut self.run else {
            let prefix: &[&[u8]] = &[
                b"--no-optional-locks",
                b"--no-replace-objects",
                b"--literal-pathspecs",
                b"-c",
                b"core.fsmonitor=false",
            ];
            let args =
                prefix.iter().chain(args).map(|arg| arg.to_vec()).collect();
            self.run = Some(Run::new(&*self.service, &self.cwd, args, limit)?);
            return Ok(None);
        };
        let Some(code) = run.step(held)? else { return Ok(None) };
        if !allowed.contains(&code) {
            let mut error = run.failed();
            error.name = failure.into();
            return Err(error);
        }
        let out = core::mem::take(&mut run.out);
        self.run = None;
        Ok(Some(out))
    }

    fn capture(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let (file, handle) = self.file.as_ref().ok_or(Error::Invalid)?;
        let mut call = bytes::Call(&mut &*ctx, *handle);
        if !self.captured {
            return self.begin_capture(ctx, held);
        }
        if self.new.len() < self.length {
            return self.capture_chunk(ctx);
        }
        let snapshot = call.snapshot()?;
        if snapshot.revision != file.expected
            || snapshot.length != self.length as u64
        {
            return Err(Error::Stale.into());
        }
        self.phase = Phase::Blob;
        Ok(())
    }

    fn begin_capture(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let (file, handle) = self.file.as_ref().ok_or(Error::Invalid)?;
        let snapshot = bytes::Call(&mut &*ctx, *handle).snapshot()?;
        if snapshot.revision != file.expected {
            return Err(Error::Stale.into());
        }
        self.length =
            usize::try_from(snapshot.length).map_err(|_| Error::NoSpace)?;
        if self.length > INPUT {
            return Err(Error::NoSpace.into());
        }
        held.vector(&mut self.new, self.length)?;
        self.captured = true;
        Ok(())
    }

    fn capture_chunk(&mut self, ctx: &dyn Calls) -> Result<(), Failure> {
        let (file, handle) = self.file.as_ref().ok_or(Error::Invalid)?;
        // Typed byte validation also runs on the owner.
        let len = (self.length - self.new.len()).min(STEP);
        let bytes = bytes::Call(&mut &*ctx, *handle).read(bytes::Read {
            expected: file.expected,
            at: self.new.len() as u64,
            len: u32::try_from(len).map_err(|_| Error::Invalid)?,
        })?;
        if bytes.len() != len {
            return Err(Error::Invalid.into());
        }
        self.new.extend(bytes);
        Ok(())
    }

    fn compare(&mut self, held: &mut Held) -> Result<(), Failure> {
        let mut budget = STEP;
        let a = (&*self.old, &self.old_lines);
        let b = (&*self.new, &self.new_lines);
        let ready = match self.phase {
            Phase::OldLines => self.old_lines.step(&self.old, &mut budget),
            Phase::NewLines => self.new_lines.step(&self.new, &mut budget),
            Phase::Align => self.align.step(a, b, &mut budget),
            Phase::Group => {
                self.patch.group(&self.align.edits, a, b, &mut budget)
            }
            Phase::Render => {
                let file = self.file.as_ref().ok_or(Error::Invalid)?;
                self.patch.render(&file.0.path, a, b, &mut budget)
            }
            _ => return Err(Error::Invalid.into()),
        }
        .map_err(comparison_failure)?;
        if !ready {
            return Ok(());
        }
        self.phase = match self.phase {
            Phase::OldLines => Phase::NewLines,
            Phase::NewLines => Phase::Align,
            Phase::Align => Phase::Group,
            Phase::Group => {
                self.reserve_patch(held)?;
                Phase::Render
            }
            Phase::Render => Phase::Done,
            _ => return Err(Error::Invalid.into()),
        };
        Ok(())
    }

    fn reserve_patch(&mut self, held: &mut Held) -> Result<(), Error> {
        if !self.patch.hunks.is_empty() {
            let estimate = self.old.len()
                + self.new.len()
                + (self.old_lines.items.len() + self.new_lines.items.len())
                    * 128
                + 65536;
            held.vector(&mut self.patch.bytes, estimate.min(patch::PATCH))?;
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Answer {
        let retained = self.status_retained();
        if self.file.is_some() {
            Answer::File {
                snapshot: Rc::new(Snapshot {
                    index: self.index,
                    old: self.old,
                    new: self.new,
                }),
                hunks: self.patch.hunks,
                patch: self.patch.bytes,
            }
        } else {
            Answer::Status {
                head: self.status.head,
                items: self.entries,
                text: self.text,
                retained,
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod capture_tests;

fn validate_repository(out: &[u8]) -> Result<(), Failure> {
    if out == b"true\nfalse\n\nsha1\n" || out == b"true\nfalse\n\nsha256\n" {
        return Ok(());
    }
    let name = if out.starts_with(b"true\nfalse\n\n") {
        "Unsupported"
    } else {
        "NotRepository"
    };
    Err(Failure { name: name.into(), detail: Vec::new() })
}

fn comparison_failure(error: Error) -> Failure {
    if error == Error::Unsupported {
        Failure { name: "Binary".into(), detail: Vec::new() }
    } else {
        error.into()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod workload_tests;

#[cfg(all(test, target_os = "linux"))]
mod status_tests;
