//! Resource dispatch; owner borrows end before every call into another Module.

use alloc::{format, string::ToString, vec::Vec};
use reovim_git_api::git_memory;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
    part,
};
use reovim_sdk::encode;

use crate::{Git, Part, git_open, patch, repository, result};

mod actions;
mod leases;
mod pages;

impl Git {
    fn next(&self) -> Result<alloc::string::String, Error> {
        let mut state = self.state.borrow_mut();
        state.made = state.made.checked_add(1).ok_or(Error::NoSpace)?;
        Ok(state.made.to_string())
    }

    fn rd(&self, cookie: u64) -> Result<Rd, Error> {
        self.state.borrow().handles.get(&cookie).map(|h| h.0).ok_or(Error::Gone)
    }

    fn node(&self, rd: Rd) -> Result<(Rd, Part), Error> {
        self.state.borrow().nodes.get(&rd).copied().ok_or(Error::Gone)
    }

    fn observe<T>(
        &self,
        ctx: &dyn Calls,
        operation: impl FnOnce() -> Result<T, Error>,
    ) -> Reply<T> {
        let before = self.memory.get();
        let outcome = operation();
        let cell = self.state.borrow().memory_cell;
        if before != self.memory.get()
            && let Some(rd) = cell
        {
            // Reporting usage must not undo an accepted open or close.
            let _ = ctx.changed(rd, reovim_kernel_interface::Kind::Modify);
        }
        outcome.into()
    }

    fn pump(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let Some((mut job, mut held)) = self.take_work(root)? else {
            return Ok(());
        };
        let outcome = job.step(ctx, &mut held).and_then(|finished| {
            self.bind_scope(root, &job).map(|()| finished)
        });
        let mut state = self.state.borrow_mut();
        let result = state.results.get_mut(&root).ok_or(Error::Gone)?;
        let changed = job.progressed() || !matches!(outcome, Ok(false));
        if changed {
            result.progress.done = result.progress.done.saturating_add(1);
        }
        let finished = match outcome {
            Ok(false) => {
                result.job = Some(job);
                false
            }
            Ok(true) => {
                completed(result, job, &mut held);
                true
            }
            Err(error) => {
                drop(job);
                result.state.ready = true;
                result.state.error = error.name;
                result.state.detail = error.detail;
                held.retain(result.state.detail.capacity());
                true
            }
        };
        result.held = Some(held);
        let children = result.children;
        drop(state);
        if changed {
            ctx.changed(children[1], reovim_kernel_interface::Kind::Modify)?;
        }
        if finished {
            ctx.changed(children[0], reovim_kernel_interface::Kind::Modify)?;
            ctx.changed(root, reovim_kernel_interface::Kind::Modify)?;
        }
        Ok(())
    }

    fn bind_scope(
        &self,
        root: Rd,
        job: &crate::job::Work,
    ) -> Result<(), crate::run::Failure> {
        let Some(scope) = job.scope() else { return Ok(()) };
        let mut state = self.state.borrow_mut();
        let repo = state.results.get(&root).ok_or(Error::Gone)?.repo;
        let repo = state.repos.get_mut(&repo).ok_or(Error::Gone)?;
        if repo.scope.as_ref().is_some_and(|bound| **bound != *scope) {
            return Err(Error::Stale.into());
        }
        repo.scope = Some(scope);
        Ok(())
    }

    fn take_work(
        &self,
        root: Rd,
    ) -> Result<Option<(crate::job::Work, crate::memory::Held)>, Error> {
        let mut state = self.state.borrow_mut();
        let result = state.results.get_mut(&root).ok_or(Error::Gone)?;
        if result.state.ready {
            return Ok(None);
        }
        let job = result.job.take().ok_or(Error::Busy)?;
        let held = result.held.take().ok_or(Error::Busy)?;
        Ok(Some((job, held)))
    }

    fn read_node(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let (root, kind) = self.node(rd)?;
        if matches!(kind, Part::Result | Part::State | Part::Progress) {
            self.pump(ctx, root)?;
        }
        let state = self.state.borrow();
        let result = state.results.get(&root);
        let bytes = match kind {
            Part::State => encode(&result.ok_or(Error::Gone)?.state),
            Part::Progress => encode(&result.ok_or(Error::Gone)?.progress),
            Part::Result => return text(result.ok_or(Error::Gone)?, at, len),
            Part::Open => b"open(root: Rd) -> repository\n".to_vec(),
            Part::Memory => encode(&git_memory::Memory {
                used: self.memory.get() as u64,
                limit: crate::memory::TOTAL as u64,
            }),
            Part::Repository => concat!(
                "status(), diff(file), blame(file), hunks(file), ",
                "branches(), log(request), show(commit), stage(hunk), ",
                "reset(hunk), checkout(branch) -> result\n",
            )
            .as_bytes()
            .to_vec(),
        };
        Ok(part(&bytes, at, len.min(65536)))
    }

    fn called(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let (_, kind) = self.node(rd)?;
        match kind {
            Part::Open if api == git_open::hash() => {
                git_open::dispatch(self, ctx, rd, number, input)
            }
            Part::Repository if api == repository::hash() => {
                repository::dispatch(self, ctx, rd, number, input)
            }
            Part::Result if api == result::hash() => {
                result::dispatch(self, ctx, rd, number, input)
            }
            _ => Err(Error::Unsupported),
        }
    }
}

impl Module for Git {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(rd, Flags::READ.union(Flags::WRITE), &self.decls[..1])?;
        let memory = ctx.register(DriverId(0), home, Some("memory"))?;
        ctx.report(memory, Flags::READ, &[git_memory::decl()])?;
        let mut state = self.state.borrow_mut();
        state.home = Some(home);
        state.memory_cell = Some(memory);
        state.nodes.insert(rd, (rd, Part::Open));
        state.nodes.insert(memory, (memory, Part::Memory));
        Ok(())
    }

    fn stop(&self) {
        self.state.take();
    }
}

impl Driver for Git {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.observe(ctx, || self.opened(ctx, rd, rights))
    }

    fn lookup(&self, _: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        let valid = name.is_empty()
            && self.node(rd).is_ok_and(|(_, part)| {
                matches!(part, Part::Repository | Part::Result)
            });
        valid.then_some(rd).ok_or(Error::Gone).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.observe(ctx, || self.read_node(ctx, self.rd(h)?, at, len))
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.observe(ctx, || self.called(ctx, self.rd(h)?, api, number, input))
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.observe(ctx, || self.closed(ctx, h))
    }
}

fn text(
    result: &crate::Observed,
    at: u64,
    len: usize,
) -> Result<Vec<u8>, Error> {
    let prefix = if !result.state.ready {
        b"pending\n".to_vec()
    } else if !result.state.error.is_empty() {
        [
            format!("error {} ", result.state.error).as_bytes(),
            &patch::quoted(b"", &result.state.detail),
            b"\n",
        ]
        .concat()
    } else {
        let name = match result.state.kind {
            1 => "status",
            2 => "diff",
            3 => "blame",
            5 => "branches",
            6 => "log",
            9 => "checkout",
            10 => "show",
            7 => "stage",
            8 => "reset",
            _ => "hunks",
        };
        format!("{name} ready\n").into_bytes()
    };
    let mut prefix = prefix;
    if result.state.truncated {
        prefix.extend_from_slice(b"output prefix (truncated)\n");
    }
    let body =
        result.answer.as_ref().map_or(b"".as_slice(), crate::job::Answer::text);
    let at = usize::try_from(at).map_err(|_| Error::Invalid)?;
    let mut out = Vec::new();
    let len = len.min(65536);
    if at < prefix.len() {
        out.extend_from_slice(
            &prefix[at..prefix.len().min(at.saturating_add(len))],
        );
    }
    let start = at.saturating_sub(prefix.len());
    if start < body.len() && out.len() < len {
        out.extend_from_slice(
            &body[start..body.len().min(start + len - out.len())],
        );
    }
    Ok(out)
}

fn completed(
    result: &mut crate::Observed,
    job: crate::job::Work,
    held: &mut crate::memory::Held,
) {
    let answer = job.finish();
    if let crate::job::Answer::Checkout { report } = &answer {
        result.state.error.clone_from(&report.error);
        result.state.detail.clone_from(&report.detail);
        result.state.truncated = report.truncated;
    }
    result.state.revision = answer.revision(result.state.revision);
    held.retain(
        answer.retained()
            + result.state.detail.capacity()
            + result.state.error.capacity(),
    );
    result.answer = Some(answer);
    result.state.ready = true;
    result.progress.total = result.progress.done;
}
