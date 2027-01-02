//! Explicit source refresh retains dirty drafts and services bounded jobs.

use super::{
    Buffers, Calls, Conflict, Draft, Error, Flags, Handle, Kind, ME, Node, Rd,
    Rights, String, Syntax, Vec, draft, encode, history, ops, part,
};
use reovim_client_api::outside;
use reovim_kernel_interface::{Op, Out};
use reovim_sdk::decode;
use reovim_text_api::{bytes, recovery, refresh};

const GONE: &str =
    "The unsaved text opened here is gone: back to the saved text";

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

impl outside::Api for Buffers {
    fn changed(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        recovery::Call(&mut ctx, self.handle(rd)?).changed()
    }

    fn known(
        &self,
        _: &dyn Calls,
        _: Rd,
        seen: outside::Seen,
    ) -> Result<outside::Known, Error> {
        self.on(seen.draft, |draft| {
            let tree = draft.tree.as_ref().ok_or(Error::Unsupported)?;
            let base = [Some(seen.head), inherited_head(draft)]
                .into_iter()
                .flatten()
                .find(|&rev| holds(tree, rev));
            Ok(outside::Known {
                head: tree.head,
                published: tree.published,
                base: base.unwrap_or(0),
                edited: draft.local_changes(),
            })
        })?
    }

    fn take(&self, ctx: &dyn Calls, _: Rd, draft: Rd) -> Result<(), Error> {
        self.on(draft, |d| {
            d.stale.get_or_insert(Conflict::Behind);
        })?;
        draft::Api::reload(self, ctx, draft)?;
        self.on(draft, |d| {
            d.inherited = d.inherited.map(|i| Inherited { taken: true, ..i });
        })
    }

    fn moved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        cursor: u64,
    ) -> Result<outside::Moved, Error> {
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let (h, over) = self.on(rd, |d| (d.h, d.over))?;
        if cursor == 0 {
            ops::ready(ctx.submit(Op::Watch { h, on: true }))?;
        }
        let (events, next) = host.polled(cursor);
        let moved = cursor == 0
            || events.iter().any(|e| e.rd == over || e.kind == Kind::Overflow);
        Ok(outside::Moved { cursor: next, moved })
    }

    fn can_overwrite(&self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        if self.overwrites(ctx, rd)?.is_none() {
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
        over: outside::Over,
    ) -> Result<bool, Error> {
        if self.overwrites(ctx, rd)?.is_none() {
            return Ok(false);
        }
        let staged =
            self.adopting(ctx, rd, || self.stage_overwrite(ctx, rd, &over))?;
        // What takes the place of their text has none of it.
        self.on(rd, |draft| draft.whose = super::Whose::Unknown)?;
        Ok(staged)
    }

    fn abandon(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        let Some(request) = self.on(rd, |d| abandonment(d))?? else {
            return Ok(());
        };
        self.restored(ctx, rd, request)
    }

    fn abandon_view(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        mount: outside::Mount,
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
        self.restored(ctx, rd, request)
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

/// The unsaved head of another Client that a draft stands on.
#[derive(Clone, Copy)]
pub struct Inherited {
    head: u64,
    published: u64,
    /// Shown by a reload, not when the draft was opened: it counts only
    /// until an undo leaves it.
    taken: bool,
}

pub(super) fn inherited(tree: &history::Tree) -> Option<Inherited> {
    let history::Tree { head, published, .. } = *tree;
    (head != published).then_some(Inherited { head, published, taken: false })
}

/// While it is open the Server counts this Client among those who hold
/// the Buffer, and keeps the unsaved head it was opened on. It goes with
/// the link, so a Client that is gone holds nothing.
pub(super) fn anchor(ctx: &dyn Calls, over: Rd) -> Result<Handle, Error> {
    ctx.open(over, Rights::READ.union(Rights::LINK))
}

/// The handle that reads and edits the Buffer, and the anchor where it has
/// a history. Both or none stay open.
pub(super) fn handles(
    ctx: &dyn Calls,
    over: Rd,
    rights: Rights,
    versioned: bool,
) -> Result<(Handle, Option<Handle>), Error> {
    let anchor = Rights::READ.union(Rights::LINK);
    let opens = [Some(rights), versioned.then_some(anchor)];
    let opens = opens.into_iter().flatten();
    let opens = opens.map(|rights| Op::Open { rd: over, rights }).collect();
    let opened =
        ctx.together(opens).into_iter().map(|reply| match ops::ready(reply)? {
            Out::Handle(h) => Ok(h),
            _ => Err(Error::Invalid),
        });
    let opened: Vec<Result<Handle, Error>> = opened.collect();
    if let Some(Err(error)) = opened.iter().find(|one| one.is_err()) {
        let open: Vec<_> = opened.iter().copied().flatten().collect();
        ops::shut(ctx, &open);
        return Err(*error);
    }
    let mut open = opened.into_iter().flatten();
    Ok((open.next().ok_or(Error::Invalid)?, open.next()))
}

impl Draft {
    pub(super) fn replace_tree(&mut self, tree: Option<history::Tree>) {
        if self.stale.is_some() {
            self.inherited = tree.as_ref().and_then(inherited);
            self.whose = super::Whose::Peer;
        }
        self.tree = tree;
    }
}

impl Buffers {
    /// `adopt` takes the Server's text and history into a draft opened
    /// before. A new anchor is opened first and held from now on: a
    /// discard returns to an unsaved head that `adopt` took.
    pub(super) fn adopting<T>(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        adopt: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        let over = self.on(rd, |d| d.over)?;
        let new = anchor(ctx, over)?;
        let adopted = adopt();
        let spare = if adopted.is_ok() {
            self.on(rd, |d| d.anchor.replace(new)).unwrap_or(Some(new))
        } else {
            Some(new)
        };
        ops::shut(ctx, spare.as_slice());
        adopted
    }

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
            Phase::Install => {
                self.adopting(ctx, job.draft, || self.refresh_install(ctx, job))
            }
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
            let head = self.returned(ctx, h, request.clone())?;
            job.conflict = true;
            return self.refresh_candidate(ctx, job, head);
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
            d.inherited = inherited(&tree);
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

    /// What a draft that closes had open for its reloads.
    pub(super) fn close_refreshes(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let anchor = self.on(draft, |d| d.anchor.take())?;
        ops::shut(ctx, anchor.as_slice());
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

/// The unsaved head this draft adopted, until a save has moved
/// `published`. Only the Server knows whether it still keeps that
/// state, so a discard goes there through [`Buffers::returned`].
pub(super) fn inherited_head(draft: &Draft) -> Option<u64> {
    let Inherited { head, published, taken } = draft.inherited?;
    let tree = draft.tree.as_ref()?;
    let counts = tree.published == published && (!taken || holds(tree, head));
    counts.then_some(head)
}

/// Whether `rev` is the head or an edit below it.
fn holds(tree: &history::Tree, rev: u64) -> bool {
    let mut at = tree.head;
    // The nodes are in revision order, a parent before its children.
    for node in tree.nodes.iter().rev().filter(|node| node.id >= rev) {
        if node.id == at && at != rev {
            at = node.parent;
        }
    }
    rev != 0 && at == rev
}

fn abandonment(draft: &Draft) -> Result<Option<recovery::Restore>, Error> {
    let tree = draft.tree.as_ref().ok_or(Error::Denied)?;
    let target = inherited_head(draft).unwrap_or(tree.published);
    // A refused first flush left no edit of ours on the shared head.
    if tree.head == target && draft.stale.is_some_and(Conflict::elsewhere) {
        return Ok(None);
    }
    let guard = discard_guard(draft)?;
    Ok(Some(recovery::Restore { guard, target }))
}

impl Buffers {
    /// The Server's head moved to the target of `request`. The Server
    /// keeps that state for the handle opened on it; should it be gone
    /// all the same, head goes to the published one and the person is
    /// told. The revision it moved to.
    fn returned(
        &self,
        mut ctx: &dyn Calls,
        h: Handle,
        mut request: recovery::Restore,
    ) -> Result<u64, Error> {
        let published = request.guard.published;
        let mut call = recovery::Call(&mut ctx, h);
        let result = call.restore(request.clone());
        if result != Err(Error::Invalid) || request.target == published {
            return result.map(|()| request.target);
        }
        request.target = published;
        call.restore(request)?;
        let _ = self.notices.say(ctx, 4, GONE);
        Ok(published)
    }

    fn restored(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: recovery::Restore,
    ) -> Result<(), Error> {
        let h = self.handle(rd)?;
        let target = request.target;
        let result = self.returned(ctx, h, request).map(|_| ());
        // A peer may already have undone the edit.
        let now = |ctx: &mut &dyn Calls| history::Call(ctx, h).current();
        if result == Err(Error::Stale)
            && now(&mut ctx).is_ok_and(|now| now.head == target)
        {
            return Ok(());
        }
        result
    }
}

fn forced_policy(draft: &Draft) -> Result<Policy, Error> {
    let guard = discard_guard(draft)?;
    Ok(match inherited_head(draft) {
        Some(target) => Policy::Restore(recovery::Restore { guard, target }),
        None => Policy::Discard(guard),
    })
}

fn discard_guard(draft: &Draft) -> Result<recovery::Guard, Error> {
    if draft.stale.is_some_and(Conflict::elsewhere) {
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

#[cfg(test)]
mod tests;
