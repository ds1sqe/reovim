//! Root readers own work and source leases; child handles never extend them.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd, Rights};
use reovim_sdk::{
    ops,
    progress::{self, Progress},
};
use reovim_text_api::{bytes, history};

use crate::{
    Git, Observed, Part, Repository, git_open, job::Job, memory::Held, parse,
    repository, result,
};

const CONTAINER: Flags = Flags::READ.union(Flags::CONTAINER);

impl Git {
    pub(super) fn opened(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        rights: Rights,
    ) -> Result<u64, Error> {
        let (root, part) = self.node(rd)?;
        let reader = rights.contains(Rights::READ);
        let cookie = self.next_cookie()?;
        match part {
            Part::Repository if reader => self.acquire_repo(ctx, root)?,
            Part::Result if reader => self.acquire_result(ctx, root)?,
            Part::State | Part::Progress => self.child_live(root)?,
            _ => {}
        }
        self.state.borrow_mut().handles.insert(cookie, (rd, reader));
        Ok(cookie)
    }

    fn next_cookie(&self) -> Result<u64, Error> {
        let mut state = self.state.borrow_mut();
        if state.handles.len() >= 1024 {
            return Err(Error::NoSpace);
        }
        state.cookie = state.cookie.checked_add(1).ok_or(Error::NoSpace)?;
        Ok(state.cookie)
    }

    fn child_live(&self, root: Rd) -> Result<(), Error> {
        let state = self.state.borrow();
        if state.results.get(&root).is_none_or(|r| r.readers == 0) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    fn acquire_repo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let (root, first) = {
            let state = self.state.borrow();
            let repo = state.repos.get(&rd).ok_or(Error::Gone)?;
            (repo.root, repo.lease.is_none())
        };
        let lease = first.then(|| ctx.open(root, Rights::READ)).transpose()?;
        let mut state = self.state.borrow_mut();
        let Some(repo) = state.repos.get_mut(&rd) else {
            drop(state);
            close_lease(ctx, lease);
            return Err(Error::Gone);
        };
        repo.lease = lease.or(repo.lease);
        repo.readers += 1;
        Ok(())
    }

    fn acquire_result(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let repo = state.results.get(&rd).ok_or(Error::Gone)?.repo;
        let first = state.results.get(&rd).ok_or(Error::Gone)?.readers == 0;
        let parent = state.repos.get_mut(&repo).ok_or(Error::Gone)?;
        let cwd = parent.cwd.clone();
        let ceiling = parent.ceiling.clone();
        parent.results += usize::from(first);
        let result = state.results.get_mut(&rd).ok_or(Error::Gone)?;
        result.readers += 1;
        if first {
            let job = Job::new(self.process.clone(), cwd, result.file.clone())
                .requested(result.state.kind)
                .requested_catalog(result.catalog.clone())
                .scoped(&ceiling, self.scopes.clone());
            let query = work(job, self.checkout.clone(), result.state.kind);
            result.job = Some(
                result.selected.take().map_or(query, crate::job::Work::Action),
            );
        }
        drop(state);
        if first {
            self.pump(ctx, rd)?;
        }
        Ok(())
    }

    pub(super) fn closed(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
    ) -> Result<(), Error> {
        let Some((rd, reader)) =
            self.state.borrow_mut().handles.remove(&cookie)
        else {
            return Err(Error::Gone);
        };
        let Ok((root, kind)) = self.node(rd) else { return Ok(()) };
        if !reader {
            return Ok(());
        }
        match kind {
            Part::Repository => self.release_repo(ctx, root, false),
            Part::Result => self.release_result(ctx, root),
            _ => Ok(()),
        }
    }

    fn release_result(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let result = state.results.get_mut(&root).ok_or(Error::Gone)?;
        result.readers -= 1;
        if result.readers != 0 {
            return Ok(());
        }
        let result = state.results.remove(&root).ok_or(Error::Gone)?;
        state.nodes.retain(|_, node| node.0 != root);
        drop(state);
        let repo = result.repo;
        let removed = retire(ctx, root, result);
        self.release_repo(ctx, repo, true)?;
        removed
    }

    fn release_repo(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        result: bool,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let repo = state.repos.get_mut(&root).ok_or(Error::Gone)?;
        if result {
            repo.results -= 1;
        } else {
            repo.readers -= 1;
        }
        if repo.readers != 0 || repo.results != 0 {
            return Ok(());
        }
        let repo = state.repos.remove(&root).ok_or(Error::Gone)?;
        state.nodes.remove(&root);
        let unused: Vec<_> = state
            .results
            .iter()
            .filter(|(_, result)| result.repo == root)
            .map(|(rd, _)| *rd)
            .collect();
        let mut retired = Vec::new();
        for rd in unused {
            let result = state.results.remove(&rd).ok_or(Error::Gone)?;
            state.nodes.retain(|_, node| node.0 != rd);
            retired.push((rd, result));
        }
        drop(state);
        for (rd, result) in retired {
            retire(ctx, rd, result)?;
        }
        if let Some(lease) = repo.lease {
            let _ = ops::close(ctx, lease);
        }
        ctx.unregister(root)
    }

    pub(super) fn query(
        &self,
        ctx: &dyn Calls,
        repo: Rd,
        kind: u8,
        file: Option<repository::File>,
    ) -> Result<Rd, Error> {
        let state = self.state.borrow();
        let parent = state.repos.get(&repo).ok_or(Error::Gone)?;
        if parent.readers == 0 {
            return Err(Error::Closed);
        }
        if state.results.len() >= 16 {
            return Err(Error::NoSpace);
        }
        drop(state);
        let held = Held::new(self.memory.clone())?;
        let file = file.map(|file| bind(ctx, file)).transpose()?;
        let registered =
            self.register_result(ctx, repo, kind, file.clone(), held);
        if registered.is_err()
            && let Some((_, h)) = file
        {
            let _ = ops::close(ctx, h);
        }
        registered
    }

    pub(super) fn catalog_query(
        &self,
        ctx: &dyn Calls,
        repo: Rd,
        request: crate::job::Request,
    ) -> Result<Rd, Error> {
        let rd = self.query(ctx, repo, request.kind(), None)?;
        self.state
            .borrow_mut()
            .results
            .get_mut(&rd)
            .ok_or(Error::Gone)?
            .catalog = Some(request);
        Ok(rd)
    }

    pub(super) fn register_result(
        &self,
        ctx: &dyn Calls,
        repo: Rd,
        kind: u8,
        file: Option<(repository::File, reovim_kernel_interface::Handle)>,
        held: Held,
    ) -> Result<Rd, Error> {
        let root = ctx.register(DriverId(0), repo, Some(&self.next()?))?;
        self.result_nodes(ctx, root)
            .and_then(|children| {
                let mut state = self.state.borrow_mut();
                state.repos.get(&repo).ok_or(Error::Gone)?;
                state.results.insert(
                    root,
                    Observed {
                        catalog: None,
                        repo,
                        readers: 0,
                        children,
                        state: result::State {
                            kind,
                            ready: false,
                            truncated: false,
                            error: alloc::string::String::new(),
                            detail: Vec::new(),
                            buffer: file.as_ref().map_or(Rd(0), |f| f.0.buffer),
                            revision: file.as_ref().map_or(0, |f| f.0.expected),
                        },
                        progress: Progress { done: 0, total: 0 },
                        file,
                        held: Some(held),
                        job: None,
                        selected: None,
                        input: None,
                        answer: None,
                    },
                );
                Ok(root)
            })
            .inspect_err(|_| {
                self.state.borrow_mut().nodes.retain(|_, n| n.0 != root);
                let _ = ctx.unregister(root);
            })
    }

    fn result_nodes(
        &self,
        ctx: &dyn Calls,
        root: Rd,
    ) -> Result<[Rd; 2], Error> {
        ctx.report(root, CONTAINER, &self.decls[2..])?;
        let state = ctx.register(DriverId(0), root, Some("state"))?;
        ctx.report(state, Flags::READ, &[])?;
        let progress = ctx.register(DriverId(0), root, Some("progress"))?;
        ctx.report(progress, Flags::READ, &[progress::decl()])?;
        let mut nodes = self.state.borrow_mut();
        nodes.nodes.insert(root, (root, Part::Result));
        nodes.nodes.insert(state, (root, Part::State));
        nodes.nodes.insert(progress, (root, Part::Progress));
        Ok([state, progress])
    }
}

impl git_open::Api for Git {
    fn open(&self, ctx: &dyn Calls, _: Rd, root: Rd) -> Result<Rd, Error> {
        let info = ops::info(ctx, root)?;
        if !info.flags.contains(Flags::READ.union(Flags::CONTAINER)) {
            return Err(Error::Invalid);
        }
        if !info.apis.contains(&reovim_fs_api::fs::hash()) {
            return Err(Error::Unsupported);
        }
        if self.state.borrow().repos.len() >= 8 {
            return Err(Error::NoSpace);
        }
        let cwd = (self.directory)(root)?;
        let ceiling = if self.ceiling.is_empty() {
            cwd.clone()
        } else {
            self.ceiling.clone()
        };
        let h = ctx.open(root, Rights::READ)?;
        ops::close(ctx, h)?;
        let home = self.state.borrow().home.ok_or(Error::Gone)?;
        let rd = ctx.register(DriverId(0), home, Some(&self.next()?))?;
        ctx.report(rd, CONTAINER.union(Flags::WRITE), &self.decls[1..2])
            .inspect_err(|_| {
                let _ = ctx.unregister(rd);
            })?;
        let mut state = self.state.borrow_mut();
        state.nodes.insert(rd, (rd, Part::Repository));
        state.repos.insert(
            rd,
            Repository {
                root,
                cwd,
                ceiling,
                scope: None,
                lease: None,
                readers: 0,
                results: 0,
            },
        );
        Ok(rd)
    }
}

fn bind(
    ctx: &dyn Calls,
    file: repository::File,
) -> Result<(repository::File, reovim_kernel_interface::Handle), Error> {
    parse::path(&file.path)?;
    if file.expected == 0 {
        return Err(Error::Invalid);
    }
    let apis = ops::info(ctx, file.buffer)?.apis;
    if ![bytes::hash(), history::hash()].iter().all(|api| apis.contains(api)) {
        return Err(Error::Unsupported);
    }
    let h = ctx.open(file.buffer, Rights::READ)?;
    Ok((file, h))
}

fn retire(ctx: &dyn Calls, rd: Rd, result: Observed) -> Result<(), Error> {
    let file = result.file.as_ref().map(|(_, handle)| *handle);
    let input = result.input;
    drop(result);
    if let Some(handle) = file {
        let _ = ops::close(ctx, handle);
    }
    close_lease(ctx, input);
    ctx.unregister(rd)
}

fn close_lease(
    ctx: &dyn Calls,
    lease: Option<reovim_kernel_interface::Handle>,
) {
    if let Some(lease) = lease {
        let _ = ops::close(ctx, lease);
    }
}

fn work(
    job: Job,
    checkout: alloc::rc::Rc<dyn reovim_git_api::checkout::Transactions>,
    kind: u8,
) -> crate::job::Work {
    if kind == 9 {
        crate::job::Work::Checkout(crate::job::Checkout::new(job, checkout))
    } else {
        crate::job::Work::Query(job)
    }
}
