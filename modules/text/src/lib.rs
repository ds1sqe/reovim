#![no_std]
#![forbid(unsafe_code)]
//! The text Driver: a Buffer over any rd it can open, or over nothing,
//! as 01-core-runtime.md describes one. Every accepted edit is a
//! stored state, `history` walks them and `publish.save` writes the
//! head back to the source. It speaks to the Kernel only: the source
//! is opened READ at `open` and explicit guarded `refresh`, and WRITE
//! at `save`. Sources are never watched.

extern crate alloc;

mod files;
mod pieces;
mod raw;
mod refreshes;
mod resident;
mod room;
mod saves;
mod states;
mod write_guard;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Kind,
    Module, Op, Out, Rd, Reply, Rights, part, spliced,
};
pub use reovim_text_api::{
    bytes, history, leaving, open, publish, refresh, text, unsaved,
};
use reovim_text_api::{leave, seen};

use states::History;

/// The api rd.
const OPEN: Flags = Flags::READ.union(Flags::WRITE);
/// A Buffer: bytes, and the `source` child below it.
const BUFFER: Flags = OPEN.union(Flags::CONTAINER);
/// Bytes asked of the source per `Read`.
const CHUNK: u32 = 64 * 1024;

enum Node {
    Open,
    /// A Buffer; over nothing when it has no source.
    Buffer {
        source: Option<Rd>,
        history: History,
    },
    /// The `source` child of a Buffer: reads give the source rd id.
    Pointer(Rd),
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    nodes: BTreeMap<Rd, Node>,
    /// Source rd to its one Buffer.
    opened: BTreeMap<Rd, Rd>,
    holders: BTreeMap<Rd, usize>,
    /// The Buffers whose last handle closed, the longest ago first.
    closed: Vec<Rd>,
    versions: BTreeMap<Rd, (Rd, write_guard::Stamp)>,
    /// Buffers over nothing made so far, for their names.
    unnamed: u64,
    /// The paths Buffers over nothing are for.
    intents: BTreeMap<Rd, String>,
    /// The link's handles on Buffers, by cookie. They
    /// count down from the top; any other handle's cookie is its rd.
    openings: BTreeMap<u64, Opening>,
    /// Bytes held across every state of every Buffer.
    held: usize,
}

/// What a [`Rights::LINK`] handle found when it was opened. Whoever
/// holds it may come back to that state,
/// so it is kept until the handle closes or a save moves `published`.
/// The Kernel closes such a handle with its link; one a Client keeps
/// for its next link would hold a state for a Client long gone.
struct Opening {
    buffer: Rd,
    head: u64,
    published: u64,
    /// The handles that go with this one, 0 while its holder stays.
    leaving: u32,
}

impl State {
    /// The Buffer or job behind a handle's cookie.
    fn behind(&self, h: u64) -> Rd {
        self.openings.get(&h).map_or(Rd(h), |opening| opening.buffer)
    }

    /// The cookie of a new handle on `rd`.
    fn cookie(&mut self, rd: Rd, rights: Rights) -> u64 {
        let Some(Node::Buffer { history, .. }) = self.nodes.get(&rd) else {
            return rd.0;
        };
        let (head, published) = (history.head(), history.published_revision());
        if !rights.contains(Rights::LINK) {
            return rd.0;
        }
        let lowest = self.openings.first_key_value();
        let cookie = lowest.map_or(u64::MAX, |(cookie, _)| cookie - 1);
        self.openings.insert(
            cookie,
            Opening { buffer: rd, head, published, leaving: 0 },
        );
        cookie
    }

    /// The states of `buffer` its open handles were opened on.
    fn opened_on(&self, buffer: Rd) -> impl Iterator<Item = u64> {
        let published = match self.nodes.get(&buffer) {
            Some(Node::Buffer { history, .. }) => history.published_revision(),
            _ => 0,
        };
        self.openings
            .values()
            .filter(move |o| o.buffer == buffer && o.published == published)
            .map(|opening| opening.head)
    }

    /// The Buffer `rd` where its text is not saved. One over nothing
    /// counts while a Client holds it: nobody can reach it after.
    fn unsaved(&self, rd: Rd, node: &Node) -> Option<open::Unsaved> {
        let Node::Buffer { source, history } = node else { return None };
        if history.head() == history.published_revision() {
            return None;
        }
        let (held, leaving) = self.held_by(rd);
        let path = if source.is_some() {
            String::new()
        } else {
            self.intents.get(&rd).filter(|_| held > 0)?.clone()
        };
        let holders = held.saturating_sub(leaving);
        let source = source.unwrap_or(Rd::NONE);
        Some(open::Unsaved { buffer: rd, source, path, holders, saving: false })
    }

    /// The links' handles on `buffer`, and how many of them are leaving.
    fn held_by(&self, buffer: Rd) -> (u32, u32) {
        let all = self.openings.values().filter(|o| o.buffer == buffer);
        all.fold((0, 0), |(held, leaving): (u32, u32), one| {
            (held + 1, leaving.saturating_add(one.leaving))
        })
    }

    fn loaded(&self, source: Rd) -> bool {
        self.opened.get(&source).is_some_and(|rd| self.holders.contains_key(rd))
    }
}

/// The Driver and its Module in one; pass it twice at `load`.
///
/// It holds at most `limit` bytes across every state of every Buffer
/// and answers `NoSpace` past that, as 01-core-runtime.md leaves
/// pressure to the Driver.
pub struct Text {
    /// The factory, then the APIs each Buffer offers.
    decls: [Decl; 12],
    hashes: [Hash; 12],
    state: RefCell<State>,
    limit: usize,
    saves: RefCell<BTreeMap<Rd, saves::Save>>,
    refreshes: RefCell<BTreeMap<Rd, refreshes::Refresh>>,
    resident: RefCell<BTreeMap<Rd, resident::Input>>,
}

/// A `Reply` the Driver needs now: `Pending` is `Busy`, it cannot wait.
fn ready(reply: Reply<Out>) -> Result<Out, Error> {
    match reply {
        Reply::Ready(result) => result,
        Reply::Pending(_) => Err(Error::Busy),
    }
}

/// Every byte of `h` from 0, one `Read` at a time.
fn read_all(ctx: &dyn Calls, h: Handle) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    loop {
        let at = bytes.len() as u64;
        let out = ready(ctx.submit(Op::Read { h, at, len: CHUNK }))?;
        let Out::Bytes(chunk) = out else { return Err(Error::Invalid) };
        if chunk.is_empty() {
            return Ok(bytes);
        }
        bytes.extend(chunk);
    }
}

/// The whole content of `source`, through a handle opened and closed
/// here.
fn fetch(ctx: &dyn Calls, source: Rd) -> Result<Vec<u8>, Error> {
    let h = ctx.open(source, Rights::READ)?;
    let bytes = read_all(ctx, h);
    let _ = ctx.submit(Op::Close { h });
    bytes
}

/// `draft` as the whole content of `source`.
fn store(ctx: &dyn Calls, source: Rd, draft: &[u8]) -> Result<(), Error> {
    let h = ctx.open(source, Rights::WRITE)?;
    let op = Op::Write { h, at: 0, bytes: draft.to_vec() };
    let out = ready(ctx.submit(op));
    let _ = ctx.submit(Op::Close { h });
    match out? {
        Out::Len(n) if usize::try_from(n) == Ok(draft.len()) => Ok(()),
        _ => Err(Error::Busy),
    }
}

/// `many`'s edits on one copy of the draft, once the head is what it
/// expected (0 for any).
fn many(history: &History, many: &text::Many) -> Result<Vec<u8>, Error> {
    if many.expected != 0 && history.head() != many.expected {
        return Err(Error::Stale);
    }
    let mut next = history.draft()?.to_vec();
    for edit in &many.edits {
        next = spliced(&next, edit.at, edit.len, edit.text.as_bytes())?;
    }
    Ok(next)
}

/// Head one state back or on, unless it is not the one expected.
fn stepped(history: &mut History, step: &seen::Step) -> Result<bool, Error> {
    if step.expected != 0 && history.head() != step.expected {
        return Err(Error::Stale);
    }
    if step.back { history.undo() } else { history.redo() }
}

/// The text Module, ready for `load`; `root` is unused.
#[must_use]
pub fn boot(_root: &str) -> Booted {
    let text = Rc::new(Text::new());
    Booted { module: text.clone(), drivers: alloc::vec![text] }
}

impl Default for Text {
    /// 256 MiB of retained data, and more where many large texts are open.
    fn default() -> Self {
        Self::with_limit(room::HELD)
    }
}

impl Text {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A Driver with a `limit` byte budget for retained data, which is
    /// also the most the open texts may have together. Open texts
    /// past 64 MiB together bring four bytes more for each of theirs.
    #[must_use]
    pub fn with_limit(limit: usize) -> Self {
        let decls = [
            open::decl(),
            leaving::decl(),
            text::decl(),
            history::decl(),
            publish::decl(),
            bytes::decl(),
            refresh::decl(),
            reovim_text_api::write_guard::decl(),
            reovim_text_api::file::decl(),
            reovim_text_api::recovery::decl(),
            seen::decl(),
            leave::decl(),
        ];
        let hashes = decls.each_ref().map(Decl::hash);
        Self {
            decls,
            hashes,
            state: RefCell::new(State::default()),
            limit,
            saves: RefCell::default(),
            refreshes: RefCell::default(),
            resident: RefCell::default(),
        }
    }

    /// Register `name` under `parent` and record what it is.
    fn add(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        name: &str,
        flags: Flags,
        apis: &[Decl],
        node: Node,
    ) -> Result<Rd, Error> {
        let rd = ctx.register(DriverId(0), parent, Some(name))?;
        ctx.report(rd, flags, apis)?;
        self.state.borrow_mut().nodes.insert(rd, node);
        Ok(rd)
    }

    /// The Buffer for `source`, made now if there is none.
    fn buffer(&self, ctx: &dyn Calls, source: Rd) -> Result<Rd, Error> {
        let state = self.state.borrow();
        let home = state.home;
        let known = state.opened.get(&source).copied();
        if let Some(rd) = known.filter(|rd| state.holders.contains_key(rd)) {
            return Ok(rd);
        }
        drop(state);
        let file = files::identity(ctx, source)?;
        let alias = file.as_ref().and_then(|id| self.loaded_file(ctx, .., id));
        if let Some(rd) = alias {
            return Ok(rd);
        }
        let known =
            known.map(|rd| self.reopened(ctx, source, rd)).transpose()?;
        if let Some(rd) = known.flatten() {
            return Ok(rd);
        }
        let home = home.ok_or(Error::Invalid)?;
        let stamp = write_guard::Stamp::capture(ctx, source, file)?;
        let rd = if let Some(input) = resident::open(ctx, source)? {
            self.byte_buffer(ctx, home, source, input)?
        } else {
            self.read_buffer(ctx, home, source)?
        };
        self.remember(rd, source, stamp);
        Ok(rd)
    }

    fn read_buffer(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        source: Rd,
    ) -> Result<Rd, Error> {
        let bytes = fetch(ctx, source)?;
        self.admitted(ctx, bytes.len(), None)?;
        self.make_room(bytes.len(), None)?;
        self.state.borrow_mut().held += bytes.len();
        let history = History::new("open", bytes);
        let node = Node::Buffer { source: Some(source), history };
        let name = source.0.to_string();
        let rd = self.add(ctx, home, &name, BUFFER, &self.decls[2..], node)?;
        let pointer = Node::Pointer(source);
        self.add(ctx, rd, "source", Flags::READ, &[], pointer)?;
        self.state.borrow_mut().opened.insert(source, rd);
        Ok(rd)
    }

    /// A Buffer over nothing: empty, named `new<n>`, without a
    /// `source` child.
    fn unnamed(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let mut state = self.state.borrow_mut();
        let home = state.home.ok_or(Error::Invalid)?;
        state.unnamed += 1;
        let name = alloc::format!("new{}", state.unnamed);
        drop(state);
        let history = History::new("new", Vec::new());
        let node = Node::Buffer { source: None, history };
        self.add(ctx, home, &name, BUFFER, &self.decls[2..], node)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let lazy = self.resident.borrow().contains_key(&rd);
        if lazy {
            return self.byte_read(ctx, rd, None, at, len);
        }
        let state = self.state.borrow();
        match state.nodes.get(&rd) {
            Some(Node::Buffer { history, .. }) => {
                Ok(part(history.draft()?, at, len))
            }
            Some(Node::Pointer(source)) => {
                Ok(part(&reovim_sdk::encode(source), at, len))
            }
            _ => Err(Error::Unsupported),
        }
    }

    /// One new state on the Buffer `rd`, labelled `label`: its text is
    /// what `f` makes of the ones there are. One Modify, and the new
    /// head's revision.
    fn edited(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        label: &str,
        f: impl FnOnce(&History) -> Result<Vec<u8>, Error>,
    ) -> Result<u64, Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Unsupported);
        };
        let next = f(history)?;
        drop(state);
        let took = next.len();
        self.make_room(took, Some(rd))?;
        let kept = self.kept(rd);
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { history, .. }) = state.nodes.get_mut(&rd)
        else {
            return Err(Error::Gone);
        };
        let freed = history.commit(label, next, took, &kept)?;
        let head = history.head();
        state.held += took;
        state.held -= freed;
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        Ok(head)
    }

    /// The draft from `at` becomes `bytes` and ends there.
    fn write(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        self.edited(ctx, rd, "write", |history| {
            let draft = history.draft()?;
            let len = draft.len() as u64 - at.min(draft.len() as u64);
            spliced(draft, at, len, bytes)
        })?;
        Ok(bytes.len())
    }

    /// The head stored to the source, then published; a Buffer over
    /// nothing has nowhere to store it.
    fn store_head(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        let state = self.state.borrow();
        let Some(Node::Buffer { source, history }) = state.nodes.get(&rd)
        else {
            return Err(Error::Unsupported);
        };
        let source = source.ok_or(Error::Invalid)?;
        let draft = history.draft()?.to_vec();
        drop(state);
        store(ctx, source, &draft)?;
        self.remember(rd, source, write_guard::capture(ctx, source)?);
        let mut state = self.state.borrow_mut();
        if let Some(Node::Buffer { history, .. }) = state.nodes.get_mut(&rd) {
            history.published();
        }
        Ok(())
    }

    /// The head stored to `target`. A Buffer over nothing takes it as
    /// its source, publishes its head there and gains its `source`
    /// child, so it goes on as that rd's Buffer; one that has a source
    /// keeps it, the copy being all that was asked for.
    fn store_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
    ) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        let state = self.state.borrow();
        let Some(Node::Buffer { source, history }) = state.nodes.get(&rd)
        else {
            return Err(Error::Unsupported);
        };
        let adopt = source.is_none() && !state.loaded(target);
        let draft = history.draft()?.to_vec();
        drop(state);
        store(ctx, target, &draft)?;
        if !adopt {
            return Ok(());
        }
        let version = write_guard::capture(ctx, target)?;
        self.adopt(ctx, rd, target)?;
        self.remember(rd, target, version);
        if let Some(Node::Buffer { history, .. }) =
            self.state.borrow_mut().nodes.get_mut(&rd)
        {
            history.published();
        }
        Ok(())
    }

    /// A closed Buffer keeps its history, but only the adopting Buffer
    /// can publish to the transferred source.
    fn adopt(&self, ctx: &dyn Calls, rd: Rd, target: Rd) -> Result<(), Error> {
        let state = self.state.borrow();
        if state.loaded(target) {
            return Err(Error::Stale);
        }
        let previous = state.opened.get(&target).copied();
        drop(state);
        let pointer = previous
            .map(|old| reovim_sdk::ops::lookup(ctx, old, "source"))
            .transpose()?;
        let new = self.add(
            ctx,
            rd,
            "source",
            Flags::READ,
            &[],
            Node::Pointer(target),
        )?;
        if let Some(pointer) = pointer
            && let Err(error) = ctx.unregister(pointer)
        {
            ctx.unregister(new)?;
            self.state.borrow_mut().nodes.remove(&new);
            return Err(error);
        }
        let mut state = self.state.borrow_mut();
        if let Some((previous, pointer)) = previous.zip(pointer) {
            state.nodes.remove(&pointer);
            state.versions.remove(&previous);
        }
        if let Some(Node::Buffer { source, .. }) =
            previous.and_then(|rd| state.nodes.get_mut(&rd))
        {
            *source = None;
        }
        let Some(Node::Buffer { source, .. }) = state.nodes.get_mut(&rd) else {
            return Err(Error::Gone);
        };
        *source = Some(target);
        state.opened.insert(target, rd);
        Ok(())
    }

    /// A move of head; a refused one is `Invalid` and emits nothing.
    fn moved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        f: impl FnOnce(&mut History) -> Result<bool, Error>,
    ) -> Result<(), Error> {
        self.validate_input(ctx, rd)?;
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { history, .. }) = state.nodes.get_mut(&rd)
        else {
            return Err(Error::Unsupported);
        };
        if !f(history)? {
            return Err(Error::Invalid);
        }
        drop(state);
        ctx.changed(rd, Kind::Modify)
    }

    /// Dispatch the declared API on `rd`.
    fn call(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let [
            open,
            leaving,
            text,
            history,
            publish,
            bytes,
            refresh,
            guard,
            file,
            recovery,
            seen,
            _,
        ] = self.hashes;
        match api {
            a if a == seen => seen::dispatch(self, ctx, rd, number, input),
            a if a == recovery => reovim_text_api::recovery::dispatch(
                self, ctx, rd, number, input,
            ),
            a if a == file => {
                reovim_text_api::file::dispatch(self, ctx, rd, number, input)
            }
            a if a == guard => reovim_text_api::write_guard::dispatch(
                self, ctx, rd, number, input,
            ),
            a if a == open => open::dispatch(self, ctx, rd, number, input),
            a if a == leaving => {
                leaving::dispatch(self, ctx, rd, number, input)
            }
            a if a == unsaved::hash() => {
                unsaved::dispatch(self, ctx, rd, number, input)
            }
            a if a == text => text::dispatch(self, ctx, rd, number, input),
            a if a == history => {
                history::dispatch(self, ctx, rd, number, input)
            }
            a if a == publish => {
                publish::dispatch(self, ctx, rd, number, input)
            }
            a if a == bytes => bytes::dispatch(self, ctx, rd, number, input),
            a if a == refresh => {
                refresh::dispatch(self, ctx, rd, number, input)
            }
            _ => Err(Error::Unsupported),
        }
    }
}

impl open::Api for Text {
    fn open(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        self.buffer(ctx, source)
    }

    fn new(&self, ctx: &dyn Calls, _: Rd) -> Result<Rd, Error> {
        self.unnamed(ctx)
    }

    fn unsaved(
        &self,
        ctx: &dyn Calls,
        _: Rd,
    ) -> Result<Vec<open::Unsaved>, Error> {
        self.pump_saves(ctx)?;
        let state = self.state.borrow();
        let found = state.nodes.iter().filter_map(|(rd, node)| {
            let text = state.unsaved(*rd, node)?;
            Some(open::Unsaved { saving: self.going_out(*rd), ..text })
        });
        Ok(found.take(1024).collect())
    }

    fn intend(
        &self,
        _: &dyn Calls,
        _: Rd,
        open::Intent { buffer, path }: open::Intent,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        if !matches!(state.nodes.get(&buffer), Some(Node::Buffer { .. })) {
            return Err(Error::Invalid);
        }
        state.intents.insert(buffer, path);
        Ok(())
    }
}

impl unsaved::Api for Text {
    fn over(&self, _: &dyn Calls, _: Rd, source: Rd) -> Result<bool, Error> {
        let state = self.state.borrow();
        let buffer = state.opened.get(&source);
        let node = buffer.and_then(|rd| state.nodes.get(rd));
        Ok(matches!(node, Some(Node::Buffer { history, .. })
            if history.head() != history.published_revision()))
    }
}

/// Called with the cookie of the handle, which stands for its holder.
impl leave::Api for Text {
    fn leave(&self, _: &dyn Calls, Rd(h): Rd, own: u32) -> Result<bool, Error> {
        let mut state = self.state.borrow_mut();
        let opening = state.openings.get_mut(&h).ok_or(Error::Invalid)?;
        opening.leaving = 0;
        let buffer = opening.buffer;
        let (held, leaving) = state.held_by(buffer);
        let alone = held.saturating_sub(leaving) <= own;
        let unsaved = matches!(state.nodes.get(&buffer),
            Some(Node::Buffer { history, .. })
                if history.head() != history.published_revision());
        if alone && unsaved && own > 0 {
            return Ok(false);
        }
        if let Some(opening) = state.openings.get_mut(&h) {
            opening.leaving = own;
        }
        Ok(true)
    }
}

impl text::Api for Text {
    fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edit: text::Edit,
    ) -> Result<(), Error> {
        let text = edit.text.as_bytes();
        self.edited(ctx, rd, "replace", |history| {
            spliced(history.draft()?, edit.at, edit.len, text)
        })
        .map(|_| ())
    }

    fn replace_many(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: text::Many,
    ) -> Result<(), Error> {
        self.edited(ctx, rd, "replace", |history| many(history, &edits))
            .map(|_| ())
    }
}

impl history::Api for Text {
    fn tree(&self, _: &dyn Calls, rd: Rd) -> Result<history::Tree, Error> {
        match self.state.borrow().nodes.get(&rd) {
            Some(Node::Buffer { history, .. }) => Ok(history.tree()),
            _ => Err(Error::Unsupported),
        }
    }

    fn current(
        &self,
        _: &dyn Calls,
        rd: Rd,
    ) -> Result<history::Current, Error> {
        match self.state.borrow().nodes.get(&rd) {
            Some(Node::Buffer { history, .. }) => Ok(history::Current {
                head: history.head(),
                published: history.published_revision(),
            }),
            _ => Err(Error::Unsupported),
        }
    }

    fn goto(&self, ctx: &dyn Calls, rd: Rd, rev: u64) -> Result<(), Error> {
        self.moved(ctx, rd, |history| history.goto(rev))
    }

    fn undo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.moved(ctx, rd, History::undo)
    }

    fn redo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.moved(ctx, rd, History::redo)
    }
}

impl seen::Api for Text {
    fn step(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        step: seen::Step,
    ) -> Result<(), Error> {
        self.moved(ctx, rd, |history| stepped(history, &step))
    }

    fn replace_many(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: text::Many,
    ) -> Result<u64, Error> {
        self.edited(ctx, rd, "replace", |history| many(history, &edits))
    }
}

impl publish::Api for Text {
    fn cancel(&self, ctx: &dyn Calls, rd: Rd, job: Rd) -> Result<bool, Error> {
        self.cancel_save(ctx, rd, job)
    }

    fn start_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, expected, (None, None), None)
    }

    fn start_save_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: publish::SaveAs,
    ) -> Result<Rd, Error> {
        let version = if request.guarded {
            // A save that has ended wrote the version there is now.
            self.saving_idle(ctx, rd)?;
            write_guard::version(ctx, request.target)?
        } else {
            None
        };
        let to = (Some(request.target), version);
        self.start_saving(ctx, rd, request.expected, to, None)
    }

    fn save(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.store_head(ctx, rd)
    }

    fn save_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
    ) -> Result<(), Error> {
        self.store_as(ctx, rd, target)
    }
}

impl Module for Text {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.state.borrow_mut().home = Some(home);
        let apis = [&self.decls[..2], &[unsaved::decl()]].concat();
        self.add(ctx, home, "open", OPEN, &apis, Node::Open).map(|_| ())
    }
}

impl Driver for Text {
    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let mut state = self.state.borrow_mut();
        if matches!(state.nodes.get(&rd), Some(Node::Buffer { .. })) {
            *state.holders.entry(rd).or_default() += 1;
            state.closed.retain(|closed| *closed != rd);
        }
        self.refresh_opened(rd);
        Reply::ok(state.cookie(rd, rights))
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let rd = self.state.borrow().behind(h);
        if self.refreshes.borrow().contains_key(&rd) {
            return self.refreshed(ctx, rd, at, len).into();
        }
        if self.saves.borrow().contains_key(&rd) {
            return self.saved(ctx, rd, at, len).into();
        }
        self.read(ctx, rd, at, len).into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        let rd = self.state.borrow().behind(h);
        self.write(ctx, rd, at, buf).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        let mut state = self.state.borrow_mut();
        let rd = state.behind(h);
        state.openings.remove(&h);
        if self.refreshes.borrow().contains_key(&rd) {
            drop(state);
            return self.close_refresh(ctx, rd).into();
        }
        match state.holders.get_mut(&rd) {
            Some(1) => {
                state.holders.remove(&rd);
                state.closed.push(rd);
            }
            Some(count) => *count -= 1,
            None => {}
        }
        drop(state);
        self.close_save(ctx, rd).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == leave::hash() {
            return leave::dispatch(self, ctx, Rd(h), method, input).into();
        }
        let rd = self.state.borrow().behind(h);
        self.call(ctx, rd, api, method, input).into()
    }
}

#[cfg(feature = "test-counters")]
impl Text {
    /// Full node lists built for this Buffer, even inside another call.
    ///
    /// ```
    /// use reovim_kernel_interface::Rd;
    /// let text = reovim_module_text::Text::new();
    /// assert_eq!(text.history_tree_builds(Rd(0)), None);
    /// ```
    #[must_use]
    pub fn history_tree_builds(&self, rd: Rd) -> Option<u64> {
        match self.state.borrow().nodes.get(&rd) {
            Some(Node::Buffer { history, .. }) => {
                Some(history.tree_builds.get())
            }
            _ => None,
        }
    }
}
