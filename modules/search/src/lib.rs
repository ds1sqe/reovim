#![no_std]
#![forbid(unsafe_code)]
//! Search views over readable Resources and directories declaring fs.scan.
//! Buffer fills retain their strict, mutable-source behavior. Directory
//! fills use sequential source leases and counted per-file outcomes.
//! Contracts and lifecycle are owned by the module's README and API.

extern crate alloc;

mod containers;
mod fill;
mod walk;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Kind,
    Module, Rd, Reply, Rights, part,
};
use reovim_pattern::Pattern;
use reovim_sdk::progress::{self, Progress};
use reovim_sdk::{Encode as _, ops};
pub use reovim_search_api::search;

use fill::Fill;

/// The api rd.
const OPEN: Flags = Flags::READ.union(Flags::WRITE);
/// A view: no bytes of its own, a Container over `matches` and
/// `progress`.
const VIEW: Flags = Flags::READ.union(Flags::CONTAINER);

enum Node {
    Open,
    /// A view: its two children.
    View {
        matches: Rd,
        progress: Rd,
        readers: usize,
    },
    /// `<n>/matches`: the entries found so far, encoded; the fill
    /// that grows them, taken out while a slice runs and put back
    /// unless it is now whole; the source and its handle, kept here
    /// too so [`Search::close_view`] and [`Search::sought`] have them
    /// even once the fill is gone; the view's `progress` rd; an error
    /// a slice hit, answered again on every later read past what is
    /// held; and how many fills this view has had, 0 for `open`'s own
    /// and one more for every `seek`.
    ///
    /// A slice carries the number of the fill it ran, so a `seek`
    /// that lands while it runs — the source's own read is a call out
    /// of this Module — is the one that stands: the slice's fill is
    /// not put back and what it found is dropped.
    Matches {
        fill: Option<Fill>,
        source: Rd,
        handle: Handle,
        entries: Vec<u8>,
        progress: Rd,
        failed: Option<Error>,
        fills: u64,
    },
    /// `<n>/progress`: the two numbers `progress` declares.
    Progress(Progress),
}

impl Node {
    const fn progress(&self) -> Option<&Progress> {
        match self {
            Self::Progress(record) => Some(record),
            _ => None,
        }
    }
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    nodes: BTreeMap<Rd, Node>,
    /// Views made so far, for their names: a count from 0 that never
    /// goes back.
    views: u64,
}

/// What a view keeps once `open` is over, for a later `seek`.
struct Kept {
    matches: Rd,
    progress: Rd,
    source: Rd,
    handle: Handle,
    /// The source length the last fill began with.
    total: u64,
    /// The number of fills the view had when the `seek` read it: a
    /// `seek` that lands while this one reads out of the Module
    /// moves it, and this one then writes nothing.
    fills: u64,
}

/// The Driver and its Module in one; pass it twice at `load`.
pub struct Search {
    decl: Decl,
    hash: Hash,
    state: RefCell<State>,
    /// The work one slice may spend: the same budget for the first
    /// slice `open` runs and for every one a read of `matches` cranks.
    budget: usize,
    containers: containers::Containers,
    handles: RefCell<BTreeMap<u64, (Rd, bool)>>,
    cookie: Cell<u64>,
}

impl Default for Search {
    /// `2^14`: the largest of five measured budgets whose slowest
    /// slice stays under 8 ms for all four patterns the minor names,
    /// on a release build over a generated 64 MiB; the table is in
    /// the commit's report, not kept here.
    fn default() -> Self {
        Self::with_budget(1 << 14)
    }
}

impl Search {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A Driver whose slices spend at most `budget`.
    #[must_use]
    pub fn with_budget(budget: usize) -> Self {
        let decl = search::decl();
        let hash = decl.hash();
        Self {
            decl,
            hash,
            state: RefCell::new(State::default()),
            budget,
            containers: containers::Containers::default(),
            handles: RefCell::new(BTreeMap::new()),
            cookie: Cell::new(0),
        }
    }

    fn new_view(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let mut state = self.state.borrow_mut();
        let home = state.home.ok_or(Error::Invalid)?;
        let name = state.views.to_string();
        state.views = state.views.checked_add(1).ok_or(Error::NoSpace)?;
        drop(state);
        ctx.register(DriverId(0), home, Some(&name))
    }

    fn directory_view(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        pattern: Pattern,
    ) -> Result<Rd, Error> {
        let view = self.new_view(ctx)?;
        let result = self.containers.create(ctx, view, source, pattern);
        if let Err(error) = result {
            let _ = ctx.unregister(view);
            return Err(error);
        }
        Ok(view)
    }

    fn still_read(&self, rd: Rd) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(Node::View { readers, .. }) = state.nodes.get_mut(&rd) else {
            return false;
        };
        *readers = readers.saturating_sub(1);
        *readers != 0
    }

    /// `open`: `view` already registered; its two children, its first
    /// slice, and its three nodes. A slice that fails having found
    /// something is kept, as [`Search::went_on`] keeps a later one:
    /// the nodes stand with those entries and `failed` set, and the
    /// cause is answered past them, on the read that asks for more.
    /// Any other failure here is the caller's to undo, by
    /// unregistering `view`.
    fn filled(
        &self,
        ctx: &dyn Calls,
        view: Rd,
        mut fill: Fill,
    ) -> Result<(), Error> {
        ctx.report(view, VIEW, &[])?;
        let matches = ctx.register(DriverId(0), view, Some("matches"))?;
        ctx.report(matches, Flags::READ, &[])?;
        let progress = ctx.register(DriverId(0), view, Some("progress"))?;
        ctx.report(progress, Flags::READ, &[progress::decl()])?;

        let handle = fill.handle();
        let source = fill.source();
        let (mut found, mut outcome) = fill::slice(&mut fill, ctx, self.budget);
        if found.len() > reovim_search_api::MATCHES {
            found.truncate(reovim_search_api::MATCHES);
            outcome = Err(Error::NoSpace);
        }
        let failed = match outcome {
            Ok(()) => None,
            // Nothing to hand on before the cause, so no view comes
            // of it and the caller answers the cause itself.
            Err(error) if found.is_empty() => return Err(error),
            Err(error) => Some(error),
        };
        let (done, total) = fill.progress();
        let whole = fill.whole();
        let mut state = self.state.borrow_mut();
        let node = Node::Matches {
            fill: (!whole).then_some(fill),
            source,
            handle,
            entries: encoded(&found),
            progress,
            failed,
            fills: 0,
        };
        state.nodes.insert(matches, node);
        state.nodes.insert(progress, Node::Progress(Progress { done, total }));
        state.nodes.insert(view, Node::View { matches, progress, readers: 0 });
        drop(state);
        // Theoretical only past this point: the nodes stand either
        // way, so a failure here would double the close this view's
        // own close already does and orphan it besides.
        let _ = ctx.changed(progress, Kind::Modify);
        Ok(())
    }

    /// `open`: the source opened by the caller, the pattern already
    /// parsed. Nothing is left registered, and the source handle is
    /// closed, unless a view comes of it.
    fn opened(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        handle: Handle,
        from: u64,
        pattern: Pattern,
    ) -> Result<Rd, Error> {
        let total = fill::measured(ctx, handle)?;
        let start = fill::line_start(ctx, handle, from, total)?;
        let view = self.new_view(ctx)?;
        let fill = Fill::new(pattern, source, handle, start, total);
        match self.filled(ctx, view, fill) {
            Ok(()) => Ok(view),
            Err(error) => {
                let _ = ctx.unregister(view);
                Err(error)
            }
        }
    }

    /// What a view keeps for a `seek`: its two cells, the source and
    /// the handle opened on it, and the length the last fill
    /// began with. While the source keeps that length, a line growing
    /// a key at a time opens and measures nothing again.
    fn kept(&self, view: Rd) -> Result<Kept, Error> {
        let state = self.state.borrow();
        let Some(Node::View { matches, progress, .. }) = state.nodes.get(&view)
        else {
            return Err(Error::Invalid);
        };
        let (matches, progress) = (*matches, *progress);
        let Some(Node::Matches { source, handle, fills, .. }) =
            state.nodes.get(&matches)
        else {
            return Err(Error::Invalid);
        };
        let Some(Node::Progress(record)) = state.nodes.get(&progress) else {
            return Err(Error::Invalid);
        };
        let (source, handle, fills) = (*source, *handle, *fills);
        Ok(Kept {
            matches,
            progress,
            source,
            handle,
            total: record.total,
            fills,
        })
    }

    /// `fill` in the view's place with its first slice already run:
    /// the list is what that slice found, the failure is its own, the
    /// progress is where it left off, and `fills` moves on, which
    /// drops whatever slice is still running over the fill before it.
    ///
    /// `Busy` where `fills` is no longer the one the `seek` read at
    /// its start: another `seek` landed while this one read the
    /// source — its two reads are calls out of this Module, the same
    /// re-entry window a slice's own read is — and that later seek is
    /// the one the view was told last. Nothing of this one goes in,
    /// as [`Self::went_on`] refuses a slice whose view moved.
    fn refilled(
        &self,
        kept: &Kept,
        fill: Fill,
        found: &[search::Match],
        failure: Option<Error>,
        fresh: Rd,
        view: Rd,
    ) -> Result<(), Error> {
        let (done, total) = fill.progress();
        let whole = fill.whole();
        let mut state = self.state.borrow_mut();
        let Some(Node::Matches { fill: slot, entries, failed, fills, .. }) =
            state.nodes.get_mut(&kept.matches)
        else {
            return Err(Error::Invalid);
        };
        if *fills != kept.fills {
            return Err(Error::Busy);
        }
        *slot = (!whole).then_some(fill);
        *entries = encoded(found);
        *failed = failure;
        *fills += 1;
        if let Some(Node::Matches { progress, .. }) =
            state.nodes.get_mut(&kept.matches)
        {
            *progress = fresh;
        }
        if let Some(Node::View { progress, .. }) = state.nodes.get_mut(&view) {
            *progress = fresh;
        }
        state.nodes.remove(&kept.progress);
        state.nodes.insert(fresh, Node::Progress(Progress { done, total }));
        Ok(())
    }

    /// `seek`: the view's list dropped and filled again from `from`,
    /// the pattern already parsed.
    ///
    /// Nothing of the view moves until the new fill stands, so a
    /// `from` whose own line cannot be read — or a first slice that
    /// fails having found nothing — leaves the list it had, as an
    /// unparsed pattern does.
    fn sought(
        &self,
        ctx: &dyn Calls,
        view: Rd,
        from: u64,
        pattern: Pattern,
    ) -> Result<(), Error> {
        let kept = self.kept(view)?;
        let total = fill::still(ctx, kept.handle, kept.total)?;
        let start = fill::line_start(ctx, kept.handle, from, total)?;
        let mut fill =
            Fill::new(pattern, kept.source, kept.handle, start, total);
        // One budgeted slice inside the call, as the fill `open`
        // makes runs one inside its own: a view a line seeks is not a
        // read behind the view the same line would have opened.
        let (mut found, mut outcome) = fill::slice(&mut fill, ctx, self.budget);
        if found.len() > reovim_search_api::MATCHES {
            found.truncate(reovim_search_api::MATCHES);
            outcome = Err(Error::NoSpace);
        }
        let failed = match outcome {
            Ok(()) => None,
            // Nothing to hand on before the cause, so the view keeps
            // the list it had, as an unparsed pattern leaves it.
            Err(error) if found.is_empty() => return Err(error),
            Err(error) => Some(error),
        };
        let fresh = ctx.register(DriverId(0), view, None)?;
        let prepared = ctx.report(fresh, Flags::READ, &[progress::decl()]);
        if let Err(error) = prepared.and_then(|()| {
            self.refilled(&kept, fill, &found, failed, fresh, view)
        }) {
            let _ = ctx.unregister(fresh);
            return Err(error);
        }
        ctx.name(kept.progress, None)?;
        ctx.name(fresh, Some("progress"))?;
        let _ = ctx.unregister(kept.progress);
        ctx.changed(kept.matches, Kind::Modify)?;
        ctx.changed(fresh, Kind::Modify)
    }

    /// The fill to crank at `at`, taken out of `rd`'s node, with the
    /// number of the fill it is: `Err` when a past slice failed,
    /// answered again; `Ok(None)` when `at` is already held, the fill
    /// is already whole, or `rd` is not a `matches` rd — either way
    /// the caller reads what is held.
    fn past_end(
        &self,
        rd: Rd,
        at: usize,
    ) -> Result<Option<(Fill, u64)>, Error> {
        let mut state = self.state.borrow_mut();
        let Some(Node::Matches { fill, entries, failed, fills, .. }) =
            state.nodes.get_mut(&rd)
        else {
            return Ok(None);
        };
        if at < entries.len() {
            return Ok(None);
        }
        if let Some(error) = *failed {
            return Err(error);
        }
        let fills = *fills;
        Ok(fill.take().map(|fill| (fill, fills)))
    }

    /// `fill` and `found` (empty on `error`) back into `rd`'s node:
    /// `entries` grown, `failed` set, `progress` set from
    /// `fill.progress()`, `fill` kept unless it is now whole. The
    /// `progress` rd, for the caller's own `changed`.
    ///
    /// `None` where `fills` is no longer the node's: a `seek` landed
    /// while the slice ran, and the fill it ran is the old pattern's.
    /// Nothing of it goes back — the entries it found would be the
    /// old pattern's in a list the seek cleared, and its fill would
    /// take the new one's place.
    fn went_on(
        &self,
        rd: Rd,
        fills: u64,
        fill: Fill,
        found: &[search::Match],
        error: Option<Error>,
    ) -> Option<Rd> {
        let (done, total) = fill.progress();
        let whole = fill.whole();
        let mut state = self.state.borrow_mut();
        let Some(Node::Matches {
            fill: slot,
            entries,
            progress,
            failed,
            fills: now,
            ..
        }) = state.nodes.get_mut(&rd)
        else {
            return Some(rd);
        };
        if *now != fills {
            return None;
        }
        let room = reovim_search_api::MATCHES
            - entries.len() / reovim_search_api::ENTRY;
        entries.extend(encoded(&found[..found.len().min(room)]));
        *failed = if found.len() > room { Some(Error::NoSpace) } else { error };
        *slot = (!whole).then_some(fill);
        let progress_rd = *progress;
        if let Some(Node::Progress(record)) = state.nodes.get_mut(&progress_rd)
        {
            *record = Progress { done, total };
        }
        Some(progress_rd)
    }

    /// What `rd` holds at `at`, whichever node it is; `Unsupported`
    /// for anything else.
    fn held(&self, rd: Rd, at: u64, len: usize) -> Result<Vec<u8>, Error> {
        let state = self.state.borrow();
        match state.nodes.get(&rd) {
            Some(Node::Matches { entries, .. }) => Ok(part(entries, at, len)),
            Some(Node::Progress(record)) => {
                Ok(part(&reovim_sdk::encode(record), at, len))
            }
            _ => Err(Error::Unsupported),
        }
    }

    /// What is already held, in what it holds; past it, `failed`
    /// answered again, one slice's new entries, `Busy` at nothing new
    /// yet, or the empty read once whole.
    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let held = usize::try_from(at).unwrap_or(usize::MAX);
        let Some((mut fill, fills)) = self.past_end(rd, held)? else {
            return self.held(rd, at, len);
        };
        let progress_rd = {
            let state = self.state.borrow();
            match state.nodes.get(&rd) {
                Some(Node::Matches { progress, .. }) => *progress,
                _ => return Err(Error::Gone),
            }
        };
        let before = self
            .state
            .borrow()
            .nodes
            .get(&progress_rd)
            .and_then(Node::progress)
            .cloned();
        let (mut found, mut outcome) = fill::slice(&mut fill, ctx, self.budget);
        if found.len() > reovim_search_api::MATCHES {
            found.truncate(reovim_search_api::MATCHES);
            outcome = Err(Error::NoSpace);
        }
        let whole = fill.whole();
        let error = outcome.err();
        let Some(progress_rd) = self.went_on(rd, fills, fill, &found, error)
        else {
            // The view was sought under this slice: it found nothing
            // for the list it is now, and the fill it left is the one
            // the seek put there, waiting for the next read.
            return Err(Error::Busy);
        };
        // A paused matcher can leave byte progress unchanged. Only report
        // actual record changes; reading a held row never notifies.
        let after = self
            .state
            .borrow()
            .nodes
            .get(&progress_rd)
            .and_then(Node::progress)
            .cloned();
        if before != after {
            ctx.changed(progress_rd, Kind::Modify)?;
        }
        if !found.is_empty() || whole || error.is_some() {
            ctx.changed(rd, Kind::Modify)?;
        }
        let error =
            self.state.borrow().nodes.get(&rd).and_then(|node| match node {
                Node::Matches { failed, .. } => *failed,
                _ => Some(Error::Gone),
            });
        if let Some(error) = error {
            return Err(error);
        }
        if !found.is_empty() {
            return self.held(rd, at, len);
        }
        if whole { Ok(Vec::new()) } else { Err(Error::Busy) }
    }

    /// The view `rd` ends: the source handle closed, its two children
    /// and itself unregistered. Closing a handle on `matches` or
    /// `progress` instead, or on `open`, does nothing.
    fn close_view(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let Some(Node::View { matches, progress, .. }) = state.nodes.get(&rd)
        else {
            return Ok(());
        };
        let (matches, progress) = (*matches, *progress);
        state.nodes.remove(&rd);
        let handle = match state.nodes.remove(&matches) {
            Some(Node::Matches { handle, .. }) => Some(handle),
            _ => None,
        };
        state.nodes.remove(&progress);
        drop(state);
        if let Some(handle) = handle {
            let _ = ops::close(ctx, handle);
        }
        ctx.unregister(rd)
    }
}

/// The bytes of every entry in `matches`, in order, with no framing
/// between them: [`search::ENTRY`] each.
fn encoded(matches: &[search::Match]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for one in matches {
        one.encode(&mut bytes);
    }
    bytes
}

impl search::Api for Search {
    fn open(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: search::Open,
    ) -> Result<Rd, Error> {
        let pattern =
            Pattern::parse(&args.pattern, args.ignorecase, args.smartcase)
                .ok_or(Error::Invalid)?;
        let info = ops::info(ctx, args.source)?;
        if info.flags.contains(Flags::CONTAINER)
            && info.apis.contains(&reovim_fs_api::scan::hash())
        {
            return self.directory_view(ctx, args.source, pattern);
        }
        let handle = ctx.open(args.source, Rights::READ)?;
        match self.opened(ctx, args.source, handle, args.from, pattern) {
            Ok(view) => Ok(view),
            Err(error) => {
                let _ = ops::close(ctx, handle);
                Err(error)
            }
        }
    }

    fn seek(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: search::Seek,
    ) -> Result<(), Error> {
        let pattern =
            Pattern::parse(&args.pattern, args.ignorecase, args.smartcase)
                .ok_or(Error::Invalid)?;
        if self.containers.contains(args.view) {
            return self.containers.seek(ctx, args.view, pattern);
        }
        self.sought(ctx, args.view, args.from, pattern)
    }
}

impl Module for Search {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.state.borrow_mut().home = Some(home);
        let open = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(open, OPEN, core::slice::from_ref(&self.decl))?;
        self.state.borrow_mut().nodes.insert(open, Node::Open);
        Ok(())
    }
}

impl Driver for Search {
    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let Some(cookie) = self.cookie.get().checked_add(1) else {
            return Reply::err(Error::NoSpace);
        };
        let reader = rights.contains(Rights::READ);
        if let Some(Node::View { readers, .. }) =
            self.state.borrow_mut().nodes.get_mut(&rd)
        {
            *readers += usize::from(reader);
        }
        self.containers.open(rd, rights);
        self.handles.borrow_mut().insert(cookie, (rd, reader));
        self.cookie.set(cookie);
        Reply::ok(cookie)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let Some((rd, _)) = self.handles.borrow().get(&h).copied() else {
            return Reply::err(Error::Closed);
        };
        if let Some(outcome) =
            self.containers.read(ctx, rd, at, len, self.budget)
        {
            return outcome.into();
        }
        self.read(ctx, rd, at, len).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let Some((rd, _)) = self.handles.borrow().get(&h).copied() else {
            return Reply::err(Error::Closed);
        };
        if api == reovim_search_api::directory::hash() {
            return reovim_search_api::directory::dispatch(
                self, ctx, rd, method, input,
            )
            .into();
        }
        if api != self.hash {
            return Reply::err(Error::Unsupported);
        }
        search::dispatch(self, ctx, rd, method, input).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        let Some((rd, reader)) = self.handles.borrow_mut().remove(&h) else {
            return Reply::err(Error::Closed);
        };
        if !reader {
            return Reply::ok(());
        }
        if let Some(outcome) = self.containers.close(ctx, rd) {
            return outcome.into();
        }
        if self.still_read(rd) {
            return Reply::ok(());
        }
        self.close_view(ctx, rd).into()
    }
}

/// The search Module, ready for `load`; `root` is unused.
#[must_use]
pub fn boot(_root: &str) -> Booted {
    let search = Rc::new(Search::new());
    Booted { module: search.clone(), drivers: alloc::vec![search] }
}

impl reovim_search_api::directory::Api for Search {
    fn outcomes(
        &self,
        _: &dyn Calls,
        rd: Rd,
        first: u64,
    ) -> Result<reovim_search_api::directory::Outcomes, Error> {
        self.containers.outcomes(rd, first)
    }
}
