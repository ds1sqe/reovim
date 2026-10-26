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
mod blame;
mod catalog;
mod checkout;
pub use catalog::Request;
pub use checkout::Checkout;
mod file;
pub use action::Action;
mod discover;
mod status;

const INPUT: usize = 8 << 20;
const STEP: usize = 16384;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Discover,
    Prefix,
    Top,
    Gitdir,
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
    Catalog,
    BlameHead,
    BlameTree,
    BlameRun,
    BlameParse,
    BlameVerify,
    Done,
}

pub struct Snapshot {
    pub scope: Rc<crate::Scope>,
    pub path: Vec<u8>,
    pub index: Vec<parse::Index>,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

pub enum Work {
    Query(Job),
    Action(Action),
    Checkout(Checkout),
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
            Self::Checkout(checkout) => checkout.step(ctx, held),
        }
    }

    pub fn scope(&self) -> Option<Rc<crate::Scope>> {
        match self {
            Self::Query(job) => job.scope(),
            Self::Action(action) => Some(action.scope()),
            Self::Checkout(checkout) => checkout.scope(),
        }
    }

    pub const fn progressed(&self) -> bool {
        match self {
            Self::Query(job) => job.progressed,
            Self::Action(action) => action.progressed,
            Self::Checkout(checkout) => checkout.progressed,
        }
    }

    pub fn finish(self) -> Answer {
        match self {
            Self::Query(job) => job.finish(),
            Self::Action(action) => action.finish(),
            Self::Checkout(checkout) => checkout.finish(),
        }
    }
}

pub enum Answer {
    Checkout {
        report: reovim_git_api::checkout::Report,
    },
    Target {
        reference: Vec<u8>,
        commit: result::Oid,
    },
    Branches {
        head: result::Head,
        items: Vec<result::Branch>,
        retained: usize,
    },
    Commits {
        items: Vec<result::Commit>,
        retained: usize,
    },
    Show {
        bytes: Vec<u8>,
    },
    Blame {
        items: Vec<result::Line>,
        retained: usize,
    },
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
            Self::Status { retained, .. }
            | Self::Blame { retained, .. }
            | Self::Branches { retained, .. }
            | Self::Commits { retained, .. } => *retained,
            Self::Show { bytes } => bytes.capacity(),
            Self::Checkout { report } => checkout::retained(report),
            Self::Target { reference, commit } => {
                reference.capacity() + commit.bytes.capacity()
            }
            Self::Mutation { .. } => 0,
            Self::File { snapshot, hunks, patch } => {
                hunks.capacity() * core::mem::size_of::<result::Hunk>()
                    + patch.capacity()
                    + snapshot.old.capacity()
                    + snapshot.new.capacity()
                    + snapshot.path.capacity()
                    + snapshot.index.capacity()
                        * core::mem::size_of::<parse::Index>()
            }
        }
    }

    pub(super) fn text(&self) -> &[u8] {
        match self {
            Self::Status { text, .. } => text,
            Self::File { patch, .. } => patch,
            Self::Show { bytes } => bytes,
            Self::Checkout { report } => &report.output,
            Self::Target { .. }
            | Self::Mutation { .. }
            | Self::Blame { .. }
            | Self::Branches { .. }
            | Self::Commits { .. } => b"",
        }
    }
}

pub struct Job {
    kind: u8,
    algorithm: u8,
    catalog: catalog::Catalog,
    blame: blame::Blame,
    service: Rc<dyn Processes>,
    cwd: Vec<u8>,
    ceiling: Vec<u8>,
    prefix: Vec<u8>,
    scope: Option<Rc<crate::Scope>>,
    scopes: crate::Scopes,
    pub(super) file: Option<(File, Handle)>,
    phase: Phase,
    progressed: bool,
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
            kind: 0,
            algorithm: 0,
            catalog: catalog::Catalog::new(),
            blame: blame::Blame::new(),
            service,
            ceiling: parent(&cwd),
            cwd,
            prefix: Vec::new(),
            scope: None,
            scopes: Rc::new(core::cell::RefCell::new(
                alloc::collections::BTreeMap::new(),
            )),
            file,
            phase: Phase::Discover,
            progressed: true,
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
        let phase = self.phase;
        let outcome = self.advance(ctx, held);
        self.progressed = self.phase != phase
            || self.run.as_ref().is_none_or(Run::progressed);
        outcome
    }

    fn advance(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        match self.phase {
            Phase::Discover | Phase::Prefix | Phase::Top | Phase::Gitdir => {
                self.discover(held)?;
            }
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
            Phase::Catalog => self.catalog(held)?,
            Phase::BlameHead
            | Phase::BlameTree
            | Phase::BlameRun
            | Phase::BlameParse
            | Phase::BlameVerify => self.blame(ctx, held)?,
            Phase::Done => return Ok(true),
        }
        Ok(matches!(self.phase, Phase::Done))
    }

    pub(super) fn scope(&self) -> Option<Rc<crate::Scope>> {
        self.scope.clone()
    }

    pub const fn requested(mut self, kind: u8) -> Self {
        self.kind = kind;
        self
    }

    pub fn requested_catalog(mut self, request: Option<Request>) -> Self {
        self.catalog.request = request;
        self
    }

    pub fn scoped(mut self, root: &[u8], scopes: crate::Scopes) -> Self {
        if !root.is_empty() {
            self.ceiling = parent(root);
        }
        self.scopes = scopes;
        self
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
            self.run = Some(Run::new(
                &*self.service,
                &self.cwd,
                &self.ceiling,
                args,
                limit,
            )?);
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
        self.phase =
            if self.kind == 3 { Phase::BlameHead } else { Phase::Blob };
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
        if self.kind == 3 && bytes.contains(&0) {
            return Err(comparison_failure(Error::Unsupported));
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
        if self.catalog.request.is_some() {
            return self.catalog.finish();
        }
        if self.kind == 3 {
            return Answer::Blame {
                retained: self.blame.retained(),
                items: self.blame.items,
            };
        }
        if let Some((file, _)) = &self.file {
            Answer::File {
                snapshot: Rc::new(Snapshot {
                    scope: self.scope.expect("discovery precedes capture"),
                    path: file.path.clone(),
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

fn parent(path: &[u8]) -> Vec<u8> {
    let path = path.strip_suffix(b"/").unwrap_or(path);
    path.iter()
        .rposition(|byte| *byte == b'/')
        .map_or_else(Vec::new, |at| path[..at].to_vec())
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
