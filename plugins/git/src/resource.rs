//! Public presentation calls admit work; only the scheduler advances it.

use crate::{Action, Git, Query, Served, marks, preview::Preview, schedule};
use alloc::{format, vec::Vec};
use reovim_client_api::{git as api, looks};
use reovim_git_api::{git_open, repository};
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Module, Rd, Reply, Rights,
};
use reovim_sdk::{cell, decode, ops, walk::ROOT};

impl Module for Git {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.home.set(home).map_err(|_| Error::Busy)?;
        self.messages.start(ctx, home)?;
        Ok(())
    }

    fn stop(&self) {
        self.served.borrow_mut().clear();
        self.browse.borrow_mut().take();
        self.displays.borrow_mut().clear();
    }
}

impl Driver for Git {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        if self.home.get() != Some(&rd) {
            return Reply::err(Error::Gone);
        }
        self.came(ctx, name, 0).into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        self.open_display(rd);
        Reply::ok(rd.0)
    }

    fn close(&self, ctx: &dyn Calls, cookie: u64) -> Reply<()> {
        self.close_display(ctx, Rd(cookie)).into()
    }

    fn read(
        &self,
        _: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if let Some(answer) = self.messages.read(Rd(cookie), at, len) {
            return answer.into();
        }
        if let Some(bytes) = self.read_display(Rd(cookie), at, len) {
            return Reply::ok(bytes);
        }
        Reply::ok(reovim_kernel_interface::part(b"Git\n", at, len))
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        hash: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if hash == reovim_client_api::chrome::pick_owner::hash() {
            return reovim_client_api::chrome::pick_owner::dispatch(
                self,
                ctx,
                Rd(h),
                method,
                input,
            )
            .into();
        }
        if hash == looks::hash() {
            return looks::dispatch(self, ctx, Rd(h), method, input).into();
        }
        if hash == api::hash() {
            return api::dispatch(self, ctx, Rd(h), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl Git {
    pub(super) fn came(
        &self,
        ctx: &dyn Calls,
        name: &str,
        now: u64,
    ) -> Result<Rd, Error> {
        let draft =
            cell::resolve(ctx, ROOT, &format!("/self/dev/buffers/{name}"))?;
        let existing = self
            .served
            .borrow()
            .iter()
            .find(|s| s.draft == draft)
            .map(|s| s.node);
        if let Some(node) = existing {
            return Ok(node);
        }
        if self.served.borrow().len() >= 8 {
            return Err(Error::NoSpace);
        }
        let source: Rd =
            decode(&ops::bytes(ctx, ops::lookup(ctx, draft, "source")?)?)?;
        let path = ops::where_is(ctx, source)?;
        if !path.starts_with("/module/fs/root/") {
            return Err(Error::Unsupported);
        }
        let (parent, file_name) =
            path.rsplit_once('/').ok_or(Error::Unsupported)?;
        let directory = cell::resolve(ctx, ROOT, parent)?;
        let buffer: Rd =
            decode(&ops::bytes(ctx, ops::lookup(ctx, draft, "over")?)?)?;
        let home = *self.home.get().ok_or(Error::Gone)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        let installed = self.install(
            ctx,
            node,
            (draft, buffer, directory),
            file_name.as_bytes(),
            now,
        );
        if installed.is_err() {
            let _ = ctx.unregister(node);
        }
        installed.map(|()| node)
    }

    fn install(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        (draft, buffer, directory): (Rd, Rd, Rd),
        path: &[u8],
        now: u64,
    ) -> Result<(), Error> {
        ctx.report(
            node,
            Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
            &[api::decl()],
        )?;
        let looks = ctx.register(DriverId(0), node, Some("looks"))?;
        ctx.report(looks, Flags::READ, &[looks::decl()])?;
        let opener = cell::resolve(ctx, ROOT, "/module/git/open")?;
        let h = ctx.open(opener, Rights::WRITE)?;
        let outcome = git_open::Call(&mut &*ctx, h).open(directory);
        let _ = ops::close(ctx, h);
        let repo = outcome?;
        let h = ctx.open(repo, Rights::READ.union(Rights::WRITE))?;
        self.served.borrow_mut().push(Served {
            node,
            looks,
            draft,
            buffer,
            path: path.to_vec(),
            repo: (repo, h),
            revision: 0,
            due: now,
            query: None,
            installed: None,
            action: None,
            preview: None,
            blame: None,
            failure: None,
            reason: None,
            not_repository: false,
        });
        Ok(())
    }

    fn index(&self, node: Rd) -> Result<usize, Error> {
        self.served
            .borrow()
            .iter()
            .position(|s| s.node == node || s.looks == node)
            .ok_or(Error::Gone)
    }

    fn clean(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        revision: u64,
    ) -> Result<usize, Error> {
        let at = self.index(node)?;
        let (draft, buffer, captured) = {
            let served = self.served.borrow();
            let served = &served[at];
            let query = served.installed.as_ref().ok_or(Error::Busy)?;
            (served.draft, served.buffer, query.revision)
        };
        if revision == 0
            || revision != captured
            || schedule::head(ctx, draft)? != captured
            || schedule::buffer_head(ctx, buffer)? != captured
        {
            return Err(Error::Stale);
        }
        Ok(at)
    }

    fn selection(
        &self,
        at: usize,
        line: u64,
    ) -> Result<(Rd, u64, usize, Rd), Error> {
        let served = self.served.borrow();
        let served = &served[at];
        if served.action.is_some() || served.preview.is_some() {
            return Err(Error::Busy);
        }
        let query = served.installed.as_ref().ok_or(Error::Busy)?;
        let (index, hunk) = marks::selected(&query.hunks, line)?;
        Ok((query.rd, hunk.id, index, served.draft))
    }

    fn selected_action(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: &api::Selected,
        reset: bool,
    ) -> Result<(), Error> {
        let at = self.clean(ctx, node, request.revision)?;
        let (rd, id, _, draft) = self.selection(at, request.line)?;
        let selected = repository::Hunk { result: rd, id };
        let pending = self.served.borrow_mut()[at].query.take();
        schedule::close_query(ctx, pending);
        let generation = schedule::generation(ctx, draft)?;
        let (_, repo) = self.served.borrow()[at].repo;
        let rd = if reset {
            repository::Call(&mut &*ctx, repo).reset(selected)?
        } else {
            repository::Call(&mut &*ctx, repo).stage(selected)?
        };
        let handle = ctx.open(rd, Rights::READ)?;
        self.served.borrow_mut()[at].action = Some(Action {
            handle,
            reset,
            generation,
            revision: request.revision,
        });
        Ok(())
    }
}

impl api::Api for Git {
    fn blame(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: api::Selected,
    ) -> Result<(), Error> {
        self.start_blame(ctx, self.index(node)?, &request)
    }

    fn branches(&self, ctx: &dyn Calls, node: Rd) -> Result<(), Error> {
        self.start_browse(ctx, self.index(node)?, true)
    }

    fn log(&self, ctx: &dyn Calls, node: Rd) -> Result<(), Error> {
        self.start_browse(ctx, self.index(node)?, false)
    }

    fn navigate(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: api::Move,
    ) -> Result<api::Destination, Error> {
        let at = self.clean(ctx, node, request.revision)?;
        let served = self.served.borrow();
        let query = served[at].installed.as_ref().ok_or(Error::Busy)?;
        marks::navigate(
            &query.hunks,
            request.line,
            request.count,
            request.backward,
        )
    }

    fn stage(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: api::Selected,
    ) -> Result<(), Error> {
        self.selected_action(ctx, node, &request, false)
    }

    fn reset(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: api::Selected,
    ) -> Result<(), Error> {
        self.selected_action(ctx, node, &request, true)
    }

    fn preview(
        &self,
        ctx: &dyn Calls,
        node: Rd,
        request: api::Selected,
    ) -> Result<(), Error> {
        let at = self.clean(ctx, node, request.revision)?;
        let (rd, _, target, _) = self.selection(at, request.line)?;
        let handle = ctx.open(rd, Rights::READ)?;
        self.served.borrow_mut()[at].preview =
            Some(Preview::new(handle, target));
        Ok(())
    }
}

impl looks::Api for Git {
    fn runs(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: looks::Range,
    ) -> Result<looks::Runs, Error> {
        let at = self.index(rd)?;
        Ok(looks::Runs {
            items: Vec::new(),
            settled: self.served.borrow()[at].query.is_none(),
        })
    }

    fn lines(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: looks::Range,
    ) -> Result<Vec<looks::Virtual>, Error> {
        Err(Error::Unsupported)
    }

    fn signs(
        &self,
        _: &dyn Calls,
        rd: Rd,
        range: looks::Range,
    ) -> Result<Vec<looks::Sign>, Error> {
        let at = self.index(rd)?;
        let served = self.served.borrow();
        let Some(query) = &served[at].installed else { return Ok(Vec::new()) };
        let first = source_line(query, range.from);
        let last = source_line(query, range.to);
        Ok(marks::signs(&query.hunks, first, last))
    }
}

fn source_line(query: &Query, at: u64) -> u64 {
    query.lines.partition_point(|&start| start <= at).saturating_sub(1) as u64
}
