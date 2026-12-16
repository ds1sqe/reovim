//! Public presentation calls admit work; only the scheduler advances it.

use crate::{
    Action, Binding, Git, Query, Served, marks, preview::Preview, schedule,
};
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
        self.waiting.borrow_mut().clear();
        self.browse.borrow_mut().take();
        self.displays.borrow_mut().clear();
    }
}

impl Driver for Git {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        if name.is_empty() {
            return Reply::err(Error::Unsupported);
        }
        if self.home.get() != Some(&rd) {
            return Reply::err(Error::Gone);
        }
        let draft =
            cell::resolve(ctx, ROOT, &format!("/self/dev/buffers/{name}"));
        draft
            .and_then(|draft| self.binding(ctx, draft, name))
            .map(|b| b.node)
            .into()
    }

    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let waiting = self
            .waiting
            .borrow()
            .values()
            .map(|(binding, _)| *binding)
            .find(|binding| binding.node == rd);
        if let Some(binding) =
            waiting.filter(|_| rights.contains(Rights::WRITE))
        {
            return self.request(ctx, binding).map(|()| rd.0).into();
        }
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
    pub(super) fn binding(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        name: &str,
    ) -> Result<Binding, Error> {
        if let Some((binding, _)) = self.waiting.borrow().get(&draft) {
            return Ok(*binding);
        }
        ops::lookup(ctx, draft, "source")?;
        if !reovim_client_region::bufferlist::listed(ctx, draft)? {
            return Err(Error::Unsupported);
        }
        let home = *self.home.get().ok_or(Error::Gone)?;
        let node = ctx.register(DriverId(0), home, Some(name))?;
        let binding = publish(ctx, draft, node).inspect_err(|_| {
            let _ = ctx.unregister(node);
        })?;
        self.waiting.borrow_mut().insert(draft, (binding, None));
        Ok(binding)
    }

    pub(super) fn admit(
        &self,
        ctx: &dyn Calls,
        binding: Binding,
        directory: Rd,
        path: &[u8],
    ) -> Result<(), Error> {
        let Binding { node, looks, draft } = binding;
        let buffer: Rd =
            decode(&ops::bytes(ctx, ops::lookup(ctx, draft, "over")?)?)?;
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
            shown: self.show_order.get(),
            visibility: crate::Visibility::Shown,
            revision: 0,
            due: 0,
            query: None,
            installed: None,
            action: None,
            preview: None,
            blame: None,
            refresh_failure: None,
            reason: None,
        });
        self.waiting.borrow_mut().remove(&draft);
        Ok(())
    }

    fn index(&self, node: Rd) -> Result<usize, Error> {
        self.served
            .borrow()
            .iter()
            .position(|s| s.node == node || s.looks == node)
            .ok_or(Error::Gone)
    }

    fn presentation(&self, node: Rd) -> Result<Option<usize>, Error> {
        match self.index(node) {
            Ok(at) => Ok(Some(at)),
            Err(_)
                if self
                    .waiting
                    .borrow()
                    .values()
                    .any(|(b, _)| b.looks == node) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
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
        self.presentation(rd)?;
        // The installed signs are complete. A later comparison signals
        // changed signs itself, without asking for a frame every turn.
        Ok(looks::Runs { items: Vec::new(), settled: true })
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
        let Some(at) = self.presentation(rd)? else { return Ok(Vec::new()) };
        let mut served = self.served.borrow_mut();
        if range.window != reovim_client_api::NONE {
            served[at].shown = self.next_show();
        }
        let Some(query) = &served[at].installed else { return Ok(Vec::new()) };
        let first = source_line(query, range.from);
        let last = source_line(query, range.to);
        Ok(marks::signs(&query.hunks, first, last))
    }
}

fn publish(ctx: &dyn Calls, draft: Rd, node: Rd) -> Result<Binding, Error> {
    ctx.report(
        node,
        Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER),
        &[api::decl()],
    )?;
    let looks = ctx.register(DriverId(0), node, Some("looks"))?;
    ctx.report(looks, Flags::READ, &[looks::decl()])?;
    Ok(Binding { draft, node, looks })
}

fn source_line(query: &Query, at: u64) -> u64 {
    query.lines.partition_point(|&start| start <= at).saturating_sub(1) as u64
}
