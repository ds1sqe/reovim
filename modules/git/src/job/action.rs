//! Hunk actions keep the selected snapshot and fence mutation authority.

use alloc::{boxed::Box, rc::Rc, vec::Vec};
use reovim_git_api::{index, result::Hunk};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;
use reovim_text_api::bytes;

use super::{Answer, Failure, Held, Job, STEP, Snapshot, file};

enum Phase {
    Verify,
    Build,
    Commit,
}

pub struct Action {
    check: Job,
    snapshot: Rc<Snapshot>,
    hunk: Hunk,
    reset: bool,
    phase: Phase,
    index: Rc<dyn index::Transactions>,
    native: Option<Box<dyn index::Transaction>>,
    staged: Vec<u8>,
    revision: u64,
    pub(super) progressed: bool,
}

impl Action {
    pub fn new(
        mut check: Job,
        snapshot: Rc<Snapshot>,
        hunk: Hunk,
        reset: bool,
        index: Rc<dyn index::Transactions>,
    ) -> Self {
        check.cwd.clone_from(&snapshot.scope.root);
        if let Some((file, _)) = &mut check.file {
            file.path.clone_from(&snapshot.path);
        }
        Self {
            check,
            snapshot,
            hunk,
            reset,
            phase: Phase::Verify,
            index,
            native: None,
            staged: Vec::new(),
            revision: 0,
            progressed: true,
        }
    }

    pub fn step(
        &mut self,
        ctx: &dyn Calls,
        held: &mut Held,
    ) -> Result<bool, Failure> {
        self.progressed = true;
        if self.native.is_some() {
            return self.publication(ctx);
        }
        self.fence(ctx)?;
        if matches!(self.phase, Phase::Verify) {
            let outcome = self.verify(held);
            self.progressed = self
                .check
                .run
                .as_ref()
                .is_none_or(super::super::run::Run::progressed);
            return outcome;
        }
        if self.reset {
            return self.reset(ctx);
        }
        if !self.build(held)? {
            return Ok(false);
        }
        let (file, _) = self.check.file.as_ref().ok_or(Error::Invalid)?;
        let expected = self.snapshot.index.first().map(|entry| index::Entry {
            mode: entry.mode,
            oid: file::hex(&entry.oid.bytes),
        });
        self.native = Some(
            self.index
                .begin(index::Request {
                    cwd: self.check.cwd.clone(),
                    path: file.path.clone(),
                    expected,
                    bytes: core::mem::take(&mut self.staged),
                })
                .map_err(failure)?,
        );
        Ok(false)
    }

    fn fence(&self, ctx: &dyn Calls) -> Result<(), Failure> {
        let (file, h) = self.check.file.as_ref().ok_or(Error::Invalid)?;
        let current = bytes::Call(&mut &*ctx, *h).snapshot()?;
        if current.revision != file.expected
            || current.length != self.snapshot.new.len() as u64
        {
            return Err(Error::Stale.into());
        }
        Ok(())
    }

    fn verify(&mut self, held: &mut Held) -> Result<bool, Failure> {
        let (file, _) = self.check.file.as_ref().ok_or(Error::Invalid)?;
        let path = file.path.clone();
        let args: &[&[u8]] = &[b"ls-files", b"--stage", b"-z", b"--", &path];
        let out = self.check.command(args, 65536, held, &[0], "GitFailed")?;
        let Some(out) = out else { return Ok(false) };
        if file::entries(&out, &path)? != self.snapshot.index {
            return Err(Error::Stale.into());
        }
        self.phase = Phase::Build;
        Ok(false)
    }

    fn build(&mut self, held: &mut Held) -> Result<bool, Failure> {
        let hunk = &self.hunk;
        let index_at =
            usize::try_from(hunk.index_at).map_err(|_| Error::Invalid)?;
        let index_end = usize::try_from(hunk.index_at + hunk.index_len)
            .map_err(|_| Error::Invalid)?;
        let buffer_at =
            usize::try_from(hunk.buffer_at).map_err(|_| Error::Invalid)?;
        let buffer_end = usize::try_from(hunk.buffer_at + hunk.buffer_len)
            .map_err(|_| Error::Invalid)?;
        let parts = [
            &self.snapshot.old[..index_at],
            &self.snapshot.new[buffer_at..buffer_end],
            &self.snapshot.old[index_end..],
        ];
        let total: usize = parts.iter().map(|part| part.len()).sum();
        if total > super::INPUT {
            return Err(Error::NoSpace.into());
        }
        if self.staged.is_empty() {
            held.vector(&mut self.staged, total)?;
        }
        append(&mut self.staged, &parts);
        Ok(self.staged.len() == total)
    }

    fn reset(&mut self, ctx: &dyn Calls) -> Result<bool, Failure> {
        let hunk = &self.hunk;
        if hunk.index_len > 65536 || hunk.buffer_len > 65536 {
            return Err(Error::NoSpace.into());
        }
        let (file, _) = self.check.file.as_ref().ok_or(Error::Invalid)?;
        let at = usize::try_from(hunk.index_at).map_err(|_| Error::Invalid)?;
        let end = usize::try_from(hunk.index_at + hunk.index_len)
            .map_err(|_| Error::Invalid)?;
        let h = ctx.open(file.buffer, Rights::READ.union(Rights::WRITE))?;
        let result = bytes::Call(&mut &*ctx, h).replace(bytes::Replace {
            expected: file.expected,
            edits: alloc::vec![bytes::Edit {
                at: hunk.buffer_at,
                len: hunk.buffer_len,
                bytes: self.snapshot.old[at..end].to_vec(),
            }],
        });
        let _ = ops::close(ctx, h);
        self.revision = result?;
        Ok(true)
    }

    fn publication(&mut self, ctx: &dyn Calls) -> Result<bool, Failure> {
        let status = self.native.as_mut().ok_or(Error::Invalid)?.poll();
        match status {
            index::Status::Pending => {
                self.progressed = false;
                Ok(false)
            }
            index::Status::Prepared => self.commit(ctx),
            index::Status::Failed(error) => Err(failure(error)),
            index::Status::Committed => {
                let (file, _) =
                    self.check.file.as_ref().ok_or(Error::Invalid)?;
                self.revision = file.expected;
                Ok(true)
            }
        }
    }

    fn commit(&mut self, ctx: &dyn Calls) -> Result<bool, Failure> {
        if matches!(self.phase, Phase::Commit) {
            self.progressed = false;
            return Ok(false);
        }
        self.fence(ctx)?;
        self.native
            .as_mut()
            .ok_or(Error::Invalid)?
            .commit()
            .map_err(failure)?;
        self.phase = Phase::Commit;
        Ok(false)
    }

    pub fn scope(&self) -> Rc<crate::Scope> {
        self.snapshot.scope.clone()
    }

    pub fn finish(self) -> Answer {
        Answer::Mutation { revision: self.revision }
    }
}

fn append(target: &mut Vec<u8>, parts: &[&[u8]]) {
    let mut skip = target.len();
    let mut budget = STEP;
    for part in parts {
        let from = skip.min(part.len());
        skip -= from;
        let take = budget.min(part.len() - from);
        target.extend_from_slice(&part[from..from + take]);
        budget -= take;
    }
}

fn failure(error: index::Failure) -> Failure {
    Failure { name: error.name, detail: error.detail }
}
