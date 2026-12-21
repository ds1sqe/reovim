//! Explicit source refresh retains dirty drafts and services bounded jobs.

use super::{
    Buffers, Calls, Conflict, Draft, Error, Flags, Handle, Kind, ME, Node, Rd,
    Rights, String, Syntax, Vec, draft, encode, history, ops, part,
};
use reovim_sdk::decode;
use reovim_text_api::{bytes, recovery, refresh};

enum Policy {
    Preserve,
    Clean,
    Discard(recovery::Guard),
    Restore(recovery::Restore),
}

enum Phase {
    Start,
    Source,
    Capture,
    Install,
}

pub struct Refresh {
    draft: Rd,
    expected: u64,
    cached: u64,
    policy: Policy,
    pub(super) readers: usize,
    remote: Option<Handle>,
    phase: Phase,
    tree: Option<history::Tree>,
    length: usize,
    candidate: Vec<u8>,
    different: bool,
    conflict: bool,
    status: draft::Refresh,
}

impl reovim_client_api::outside::Api for Buffers {
    fn changed(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        recovery::Call(&mut ctx, self.handle(rd)?).changed()
    }

    fn can_overwrite(&self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        if self.on(rd, |d| super::overwrite::candidate(d))??.is_none() {
            return Ok(false);
        }
        self.check_live_text(ctx, rd)?;
        Ok(true)
    }

    fn finish_line(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
    ) -> Result<(), Error> {
        let generation = self.on(rd, |d| line_generation(d, at))??;
        let edit = reovim_text_api::text::Edit {
            at,
            len: 0,
            text: String::from("\n"),
        };
        self.edited(ctx, rd, 0, &[edit])?;
        self.on(rd, |d| d.automatic_eol = generation)
    }

    fn overwrite(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        fix_eol: bool,
    ) -> Result<bool, Error> {
        self.stage_overwrite(ctx, rd, fix_eol)
    }

    fn abandon(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        let Some(request) = self.on(rd, |d| abandonment(d))?? else {
            return Ok(());
        };
        restore(&mut ctx, self.handle(rd)?, request)
    }

    fn abandon_view(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        mount: reovim_client_api::outside::Mount,
    ) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        self.saving_idle(ctx, mount.draft)?;
        let request = self.on(mount.draft, |draft| {
            (draft.over == mount.view).then_some(()).ok_or(Error::Stale)?;
            let mut guard = discard_guard(draft)?;
            guard.source = mount.source;
            let target = inherited_head(draft).unwrap_or(guard.published);
            Ok(recovery::Restore { guard, target })
        })??;
        let original = self.on(rd, |draft| (draft.over, draft.source))?;
        if original != (mount.buffer, Some(mount.source)) {
            return Err(Error::Stale);
        }
        restore(&mut ctx, self.handle(rd)?, request)
    }

    fn discard(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_refresh(ctx, rd, expected, true)
    }
}

impl Buffers {
    /// Only a definite refusal of the write's own edit can undo it.
    /// Later typing belongs to the person and must survive the conflict.
    pub(super) fn retire_eol(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        if !self.on(rd, |d| d.automatic_eol.take() == Some(d.generation))? {
            return Ok(());
        }
        self.clear_flush(rd)?;
        self.on(rd, |d| {
            d.generation = d.generation.checked_add(1).ok_or(Error::NoSpace)?;
            d.pending.clear();
            d.working = None;
            super::Rc::make_mut(&mut d.bytes).pop();
            d.stale = Some(Conflict::Behind);
            d.flush_error = Some(Error::Stale);
            Ok(())
        })??;
        self.syntax(rd, |s| s.retire(ctx))?;
        ctx.changed(rd, Kind::Modify)
    }

    pub(super) fn start_refresh(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        discard: bool,
    ) -> Result<Rd, Error> {
        if expected == 0 {
            return Err(Error::Invalid);
        }
        let (cached, clean, over, external) =
            self.on(rd, |d| initial(d, expected))??;
        let policy = if discard {
            self.on(rd, |draft| forced_policy(draft))??
        } else if clean {
            Policy::Clean
        } else {
            Policy::Preserve
        };
        if !ops::info(ctx, over)?.apis.contains(&refresh::hash()) {
            return Err(Error::Unsupported);
        }
        if self.refresh_count() >= 64 {
            return Err(Error::NoSpace);
        }
        self.saving_idle(ctx, rd)?;
        let job = ctx.register(ME, rd, None)?;
        if let Err(error) = ctx.report(job, Flags::READ, &[]) {
            let _ = ctx.unregister(job);
            return Err(error);
        }
        self.state.borrow_mut().nodes.insert(
            job,
            Node::Refresh(Refresh {
                draft: rd,
                expected,
                cached,
                policy,
                readers: 0,
                remote: None,
                phase: Phase::Start,
                tree: None,
                length: 0,
                candidate: Vec::new(),
                different: false,
                conflict: false,
                status: draft::Refresh {
                    done: false,
                    error: String::new(),
                    generation: expected,
                    external,
                },
            }),
        );
        Ok(job)
    }

    fn refresh_count(&self) -> usize {
        self.state
            .borrow()
            .nodes
            .values()
            .filter(|node| matches!(node, Node::Refresh(_)))
            .count()
    }

    pub(super) fn source_refreshed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let Some(Node::Refresh(mut job)) =
            self.state.borrow_mut().nodes.remove(&rd)
        else {
            return Err(Error::Gone);
        };
        let notify = self.advance_refresh(ctx, &mut job);
        let answer = part(&encode(&job.status), at, len);
        self.state.borrow_mut().nodes.insert(rd, Node::Refresh(job));
        if notify {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(answer)
    }

    fn advance_refresh(&self, ctx: &dyn Calls, job: &mut Refresh) -> bool {
        if job.status.done {
            return false;
        }
        let step = self.refresh_step(ctx, job);
        if step == Err(Error::Busy) {
            return false;
        }
        match step {
            Ok(false) => return false,
            Ok(true) => {}
            Err(error) => job.status.error = alloc::format!("{error:?}"),
        }
        if job.conflict && !job.status.error.is_empty() {
            let _ = self.flag_external(ctx, job.draft);
        }
        job.status.generation =
            self.on(job.draft, |d| d.generation).unwrap_or(job.expected);
        job.status.external = self
            .on(job.draft, |d| d.stale == Some(Conflict::External))
            .unwrap_or(job.status.external);
        job.status.done = true;
        release(ctx, job);
        true
    }

    fn refresh_step(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        match job.phase {
            Phase::Start => self.refresh_start(ctx, job),
            Phase::Source => self.refresh_source(ctx, job),
            Phase::Capture => self.refresh_capture(ctx, job),
            Phase::Install => self.refresh_install(ctx, job),
        }
    }

    fn refresh_start(
        &self,
        mut ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        let h = self.handle(job.draft)?;
        self.refresh_local(job)?;
        if let Policy::Restore(request) = &job.policy {
            recovery::Call(&mut ctx, h).restore(request.clone())?;
            job.conflict = true;
            return self.refresh_candidate(ctx, job, request.target);
        }
        let remote = if let Policy::Discard(guard) = &job.policy {
            recovery::Call(&mut ctx, h).reload(guard.clone())?
        } else {
            let snapshot = bytes::Call(&mut ctx, h).snapshot()?;
            refresh::Call(&mut ctx, h).start(snapshot.revision)?
        };
        job.remote = Some(ctx.open(remote, Rights::READ)?);
        job.phase = Phase::Source;
        Ok(false)
    }

    fn refresh_source(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        let remote = job.remote.ok_or(Error::Gone)?;
        let status: refresh::Status = decode(&ops::read(ctx, remote, 0, 128)?)?;
        if !status.done {
            return Ok(false);
        }
        job.conflict = status.changed;
        if !status.error.is_empty() {
            job.conflict = status.error == "Stale";
            return Err(named(&status.error));
        }
        self.refresh_candidate(ctx, job, status.revision)
    }

    fn refresh_candidate(
        &self,
        mut ctx: &dyn Calls,
        job: &mut Refresh,
        revision: u64,
    ) -> Result<bool, Error> {
        let h = self.handle(job.draft)?;
        let snapshot = bytes::Call(&mut ctx, h).snapshot()?;
        job.conflict |= snapshot.revision != job.cached;
        if snapshot.revision != revision {
            return Err(Error::Stale);
        }
        self.refresh_local(job)?;
        if !job.conflict {
            return Ok(true);
        }
        if matches!(job.policy, Policy::Preserve) {
            return Err(Error::Stale);
        }
        let tree = history::Call(&mut ctx, h).tree()?;
        if tree.head != revision {
            return Err(Error::Stale);
        }
        job.length =
            usize::try_from(snapshot.length).map_err(|_| Error::NoSpace)?;
        self.refresh_room(job.length)?;
        job.candidate
            .try_reserve_exact(job.length)
            .map_err(|_| Error::NoSpace)?;
        self.refresh_room(job.candidate.capacity())?;
        job.different = self.on(job.draft, |d| d.bytes.len() != job.length)?;
        job.tree = Some(tree);
        job.phase = Phase::Capture;
        Ok(false)
    }

    fn refresh_local(&self, job: &Refresh) -> Result<(), Error> {
        self.on(job.draft, |d| validate_local(d, job))?
    }

    fn refresh_room(&self, next: usize) -> Result<(), Error> {
        let used: usize = self
            .state
            .borrow()
            .nodes
            .values()
            .filter_map(|node| match node {
                Node::Refresh(job) => Some(job.candidate.capacity()),
                _ => None,
            })
            .sum();
        if next > (64_usize << 20).saturating_sub(used) {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    fn refresh_capture(
        &self,
        mut ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        if job.candidate.len() == job.length {
            job.phase = Phase::Install;
            return Ok(false);
        }
        let at = job.candidate.len();
        let count = (job.length - at).min(16384);
        let tree = job.tree.as_ref().ok_or(Error::Invalid)?;
        let chunk = bytes::Call(&mut ctx, self.handle(job.draft)?).read(
            bytes::Read {
                expected: tree.head,
                at: at as u64,
                len: u32::try_from(count).map_err(|_| Error::Invalid)?,
            },
        )?;
        if chunk.len() != count {
            return Err(Error::Invalid);
        }
        job.different |= self.on(job.draft, |d| {
            d.bytes.get(at..at + count) != Some(chunk.as_slice())
        })?;
        job.candidate.extend(chunk);
        Ok(false)
    }

    fn refresh_install(
        &self,
        mut ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        self.refresh_local(job)?;
        let tree = job.tree.take().ok_or(Error::Invalid)?;
        let snapshot =
            bytes::Call(&mut ctx, self.handle(job.draft)?).snapshot()?;
        if snapshot.revision != tree.head {
            return Err(Error::Stale);
        }
        self.on(job.draft, |d| {
            let generation = d
                .generation
                .checked_add(u64::from(job.different))
                .ok_or(Error::NoSpace)?;
            d.bytes = super::Rc::new(core::mem::take(&mut job.candidate));
            d.generation = generation;
            d.inherited = super::inherited(&tree);
            d.tree = Some(tree);
            d.pending.clear();
            d.corrections = None;
            d.stale = None;
            Ok(())
        })??;
        self.syntax(job.draft, |s| s.retire(ctx))?;
        self.syntax(job.draft, Syntax::retry)?;
        ctx.changed(job.draft, Kind::Modify)?;
        job.conflict = false;
        Ok(true)
    }

    fn flag_external(&self, ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        self.on(draft, |d| {
            d.stale = Some(Conflict::External);
        })?;
        ctx.changed(draft, Kind::Modify)
    }

    pub(super) fn close_refresh(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let Some(Node::Refresh(job)) = state.nodes.get_mut(&rd) else {
            return Err(Error::Gone);
        };
        job.readers -= 1;
        if job.readers > 0 {
            return Ok(());
        }
        drop(state);
        self.retire_refresh(ctx, rd)
    }

    fn retire_refresh(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let Some(Node::Refresh(mut job)) =
            self.state.borrow_mut().nodes.remove(&rd)
        else {
            return Err(Error::Gone);
        };
        release(ctx, &mut job);
        ctx.unregister(rd)
    }

    pub(super) fn close_refreshes(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .state
            .borrow()
            .nodes
            .iter()
            .filter_map(|(rd, node)| match node {
                Node::Refresh(job) if job.draft == draft => Some(*rd),
                _ => None,
            })
            .collect();
        for rd in jobs {
            self.retire_refresh(ctx, rd)?;
        }
        Ok(())
    }
}

fn release(ctx: &dyn Calls, job: &mut Refresh) {
    if let Some(remote) = job.remote.take() {
        let _ = ops::close(ctx, remote);
    }
    job.candidate = Vec::new();
    job.tree = None;
}

fn named(name: &str) -> Error {
    match name {
        "Gone" => Error::Gone,
        "Denied" => Error::Denied,
        "Stale" => Error::Stale,
        "NoSpace" => Error::NoSpace,
        "Unsupported" => Error::Unsupported,
        "Closed" => Error::Closed,
        "Cancelled" => Error::Cancelled,
        "Busy" => Error::Busy,
        _ => Error::Invalid,
    }
}

fn line_generation(draft: &Draft, at: u64) -> Result<Option<u64>, Error> {
    if at != draft.bytes.len() as u64 || at == 0 || draft.bytes.ends_with(b"\n")
    {
        return Err(Error::Invalid);
    }
    let tree = draft.tree.as_ref().ok_or(Error::Denied)?;
    let base = inherited_head(draft).unwrap_or(tree.published);
    if draft.local_changes() || tree.head != base {
        return Ok(None);
    }
    // Reserve both the edit and its possible rollback.
    let next = draft.generation.checked_add(2).ok_or(Error::NoSpace)?;
    Ok(Some(next - 1))
}

fn inherited_head(draft: &Draft) -> Option<u64> {
    let (head, published) = draft.inherited?;
    (draft.tree.as_ref()?.published == published).then_some(head)
}

fn abandonment(draft: &Draft) -> Result<Option<recovery::Restore>, Error> {
    let tree = draft.tree.as_ref().ok_or(Error::Denied)?;
    let target = inherited_head(draft).unwrap_or(tree.published);
    // A refused first flush left no edit of ours on the shared head.
    if tree.head == target
        && matches!(draft.stale, Some(Conflict::Concurrent | Conflict::Behind))
    {
        return Ok(None);
    }
    let guard = discard_guard(draft)?;
    Ok(Some(recovery::Restore { guard, target }))
}

fn restore(
    ctx: &mut &dyn Calls,
    h: Handle,
    request: recovery::Restore,
) -> Result<(), Error> {
    let target = request.target;
    let result = recovery::Call(ctx, h).restore(request);
    // A peer may already have undone the edit.
    if result == Err(Error::Stale)
        && history::Call(ctx, h).current().is_ok_and(|now| now.head == target)
    {
        return Ok(());
    }
    result
}

fn forced_policy(draft: &Draft) -> Result<Policy, Error> {
    let guard = discard_guard(draft)?;
    Ok(match inherited_head(draft) {
        Some(target) => Policy::Restore(recovery::Restore { guard, target }),
        None => Policy::Discard(guard),
    })
}

fn discard_guard(draft: &Draft) -> Result<recovery::Guard, Error> {
    if matches!(draft.stale, Some(Conflict::Concurrent | Conflict::Behind)) {
        return Err(Error::Stale);
    }
    if draft.local_changes() || draft.command.is_some() {
        return Err(Error::Busy);
    }
    let tree = draft.tree.as_ref().ok_or(Error::Denied)?;
    Ok(recovery::Guard {
        source: draft.source.ok_or(Error::Invalid)?,
        head: tree.head,
        published: tree.published,
    })
}

fn initial(
    draft: &Draft,
    expected: u64,
) -> Result<(u64, bool, Rd, bool), Error> {
    if draft.generation != expected {
        return Err(Error::Stale);
    }
    let tree = draft.tree.as_ref().ok_or(Error::Unsupported)?;
    if draft.source.is_none() || draft.byte_source || draft.paging.is_some() {
        return Err(Error::Unsupported);
    }
    Ok((
        tree.head,
        draft.stale.is_none()
            && tree.head == tree.published
            && draft.pending.is_empty(),
        draft.over,
        draft.stale == Some(Conflict::External),
    ))
}

fn validate_local(draft: &Draft, job: &Refresh) -> Result<(), Error> {
    if draft.generation != job.expected
        || draft.tree.as_ref().is_none_or(|tree| tree.head != job.cached)
    {
        return Err(Error::Stale);
    }
    Ok(())
}
