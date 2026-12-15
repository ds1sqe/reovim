//! `/self/dev/buffers`, the Client's drafts over the server's Buffers.
//!
//! A draft holds the bytes the screen is laid out on. An edit splices
//! them and joins a pending revision, which is no wire message at all,
//! and a `sync` freezes a revision boundary. Owned frame writes advance
//! on later turns, retaining accepted bytes and later boundaries in order.
//! A fitting batch is one server state and one undo step; overflow spanning
//! invalid source units may require several bounded raw transactions.
//!
//! Once the server refuses a flush because another Client's run
//! landed in front of this one, the draft is stale: what was typed
//! and what was pending both stay exactly as they were, and every
//! further `sync`, undo, redo, save and edit answers `Stale` too,
//! with no wire message. Reload adopts the server head. An explicit
//! overwrite stages the visible file on that head instead.
//!
//! ```text
//! /self/dev/buffers/         call: open, scratch, close
//! /self/dev/buffers/0        read/write, a Container: the draft's
//!                            bytes; text, history, publish, draft
//! /self/dev/buffers/0/over   read: the server Buffer's rd
//! /self/dev/buffers/0/source read: the file's rd, where there is one
//! /self/dev/buffers/0/tokens call: view.tokens, when syntax is available
//! ```
//!
//! A tokens cache is fresh up to the Client's last event poll. It opens
//! a server syntax view on the first query and feeds live draft edits;
//! contained ranges at that generation answer without a server request.
//!
//! A source-less draft's `owner` cell is an encoded Rd, initially NONE.
//! Claiming it once binds the draft to that Plugin's unload lifecycle;
//! later writes are Busy. Claimed drafts are disposable and cannot save
//! as a source. Drafts over read-only local Plugin sources also have this
//! cell and require an owner from the source's Plugin. Other source-backed
//! drafts have no owner cell; a normal scratch gaining a source loses its
//! unclaimed owner cell. The bufferline omits claimed drafts, including
//! transcripts and its own presentation text. Buffer listings and cycling
//! also omit claimed command output.
//!
//! This is the second Driver of the `dev` Module and holds none of
//! what `Dev` holds: a draft needs `ctx` and nothing else, the server
//! Buffer being an rd the union routes. Every method that needs the
//! server's truth flushes first, here, where a caller cannot forget
//! it, and no borrow of the state outlives a submit: a flush goes down
//! the wire from inside a slot the Host called.

mod canonical;
mod flushing;
mod history_turn;
mod overwrite;
mod ownership;
mod paging;
mod pending;
mod refreshes;
mod saves;
mod syntax;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::{Rc, Weak};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_client_api::{NONE, buffers, draft, part};
use reovim_kernel_interface::{
    Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Kind, Rd, Reply,
    Rights, Token, spliced,
};
use reovim_sdk::{cell, encode, ops};
use reovim_syntax_api::view;
use reovim_text_api::{
    bytes, history, open as text_open, pages, publish, readback, text,
};

use crate::Host;
use crate::client::ROOT;
use flushing::{Credit, Flush, Freeze, Working};
use history_turn::Command;
use paging::presentation;
use syntax::{Syntax, geometry};

/// This Driver's number in the `dev` Module.
const ME: DriverId = DriverId(1);

/// Where a Buffer of the server's is made.
const TEXT: &str = "/module/text/open";

/// The local edit log follows text.Many's cap. A full deferred queue
/// retains an anchor and dirty interval instead of refusing more typing.
const EDITS: usize = 256;
// Reserve framing room inside the owned transport's 16 MiB request bound.
const PENDING_BYTES: usize = 15 * 1024 * 1024;

/// The list and a draft alike: what it holds, and what stands below
/// it.
const NODE: Flags = Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Conflict {
    Concurrent,
    Behind,
    External,
}

/// One draft: the Buffer it is over, and what has not gone down yet.
struct Draft {
    /// The server Buffer, and the handle this Driver holds on it.
    over: Rd,
    h: Handle,
    source: Option<Rd>,
    /// The draft; what the View is laid out on.
    bytes: Rc<Vec<u8>>,
    generation: u64,
    byte_source: bool,
    paging: Option<paging::Paging>,
    /// The server's history as of the last flush. Its head is the
    /// revision the pending edits are taken against.
    tree: Option<history::Tree>,
    // The unsaved head already present when we adopted another Client's work.
    inherited: Option<(u64, u64)>,
    pending: Vec<text::Edit>,
    working: Option<Working>,
    /// Never replay the pending offsets after a conflict.
    stale: Option<Conflict>,
    /// Generation whose only local change is a write's final LF.
    automatic_eol: Option<u64>,
    readback: bool,
    raw: bool,
    corrections: Option<(u64, readback::Changed)>,
    syntax: Option<Box<Syntax>>,
    flush: Option<Box<Flush>>,
    queued: VecDeque<Box<Flush>>,
    freeze: Freeze,
    flush_error: Option<Error>,
    flush_notice: Option<Box<(u64, String)>>,
    command: Option<Box<Command>>,
}

fn inherited(tree: &history::Tree) -> Option<(u64, u64)> {
    (tree.head != tree.published).then_some((tree.head, tree.published))
}

impl Draft {
    fn replace_tree(&mut self, tree: Option<history::Tree>) {
        if self.stale.is_some() {
            self.inherited = tree.as_ref().and_then(inherited);
        }
        self.tree = tree;
    }

    fn local_changes(&self) -> bool {
        !self.pending.is_empty()
            || self.working.is_some()
            || self.flush.is_some()
            || !self.queued.is_empty()
    }

    const fn mark_conflict(&mut self, stale: bool) {
        if stale && self.stale.is_none() {
            self.stale = Some(Conflict::Concurrent);
        }
    }

    fn origin(&self) -> u64 {
        self.paging.as_ref().map_or(0, paging::Paging::origin)
    }

    fn length(&self) -> u64 {
        self.paging
            .as_ref()
            .map_or(self.bytes.len() as u64, |page| page.shape.length)
    }

    fn over_budget(&self, edits: usize, bytes: usize) -> bool {
        self.pending.len() + edits > EDITS
            || self
                .pending
                .iter()
                .map(|edit| edit.text.len())
                .sum::<usize>()
                .saturating_add(bytes)
                > PENDING_BYTES
    }

    fn overflow(&mut self, edits: usize, bytes: usize) -> bool {
        if !self.over_budget(edits, bytes) {
            return false;
        }
        if let Some(log) = self.working.as_mut() {
            log.overflow = true;
        }
        self.pending.clear();
        true
    }

    fn base(&self) -> Result<&history::Tree, Error> {
        self.queued
            .back()
            .or(self.flush.as_ref())
            .map(|flush| &flush.predicted)
            .or(self.tree.as_ref())
            .ok_or(Error::Denied)
    }

    fn published(&mut self, revision: u64) -> Result<(), Error> {
        self.tree.as_mut().ok_or(Error::Denied)?.published = revision;
        for flush in self.flush.iter_mut().chain(self.queued.iter_mut()) {
            flush.published(revision);
        }
        Ok(())
    }

    fn edited_bytes(&self, edits: &[text::Edit]) -> Result<Vec<u8>, Error> {
        if self.stale.is_some() {
            return Err(Error::Stale);
        }
        if self.byte_source {
            return Err(Error::Denied);
        }
        self.revision()?;
        let mut next = self.bytes.as_ref().clone();
        for edit in edits {
            let edit = paging::local(self, edit)?;
            canonical::edit_boundary(&next, &edit, self.readback)?;
            next = spliced(&next, edit.at, edit.len, edit.text.as_bytes())?;
        }
        paging::validate_body(self.paging.as_ref(), &next)?;
        Ok(next)
    }

    fn published_tree(&mut self, tree: &history::Tree) -> Result<(), Error> {
        let cached = self.tree.as_mut().ok_or(Error::Denied)?;
        if !tree.nodes.iter().any(|node| node.id == cached.head) {
            return Err(Error::Stale);
        }
        cached.nodes.clone_from(&tree.nodes);
        self.published(tree.published)
    }

    fn content(&mut self, bytes: Vec<u8>) -> Result<(), Error> {
        if *self.bytes != bytes {
            self.generation =
                self.generation.checked_add(1).ok_or(Error::NoSpace)?;
            self.bytes = Rc::new(bytes);
            self.corrections = None;
        }
        Ok(())
    }

    fn refreshed(
        &mut self,
        bytes: Vec<u8>,
        paging: Option<paging::Paging>,
    ) -> Result<(), Error> {
        let moved = self
            .paging
            .as_ref()
            .zip(paging.as_ref())
            .is_some_and(|(before, after)| before.shape != after.shape);
        if moved && *self.bytes == bytes {
            self.generation =
                self.generation.checked_add(1).ok_or(Error::NoSpace)?;
            self.corrections = None;
        }
        self.content(bytes)?;
        self.paging = paging;
        Ok(())
    }

    /// The revision a reader sees: the last flushed one, or the one
    /// the flush will make while edits are pending.
    ///
    /// modules/text numbers a state by how many it holds and not by
    /// its parent, so the one the flush will make is one past the
    /// last, which after an undo is not one past head.
    fn revision(&self) -> Result<u64, Error> {
        let tree = self.base()?;
        if self.pending.is_empty() && self.working.is_none() {
            Ok(tree.head)
        } else {
            Ok(tree.nodes.len() as u64 + 1)
        }
    }

    /// The tree a reader sees, which is the server's with the node the
    /// flush will make: a prediction, the server numbering revisions
    /// from 1 in the order made, and it is what makes `head !=
    /// published` true while a person is typing.
    fn tree(&self) -> Result<history::Tree, Error> {
        let mut tree = self.base()?.clone();
        if self.pending.is_empty() && self.working.is_none() {
            return Ok(tree);
        }
        tree.nodes.push(history::Node {
            id: self.revision()?,
            parent: tree.head,
            label: String::from("replace"),
        });
        tree.head = self.revision()?;
        Ok(tree)
    }
}

/// Which rd of this Driver's an rd is.
enum Node {
    /// `/self/dev/buffers` itself.
    List,
    Draft(Draft),
    Save(saves::Save),
    Refresh(refreshes::Refresh),
    /// An `over` or a `source` child: a read gives the rd it names.
    Pointer(Rd),
    Tokens(Rd),
    Syntax(Rd),
    Owner {
        draft: Rd,
        owner: Rd,
        lease: Option<(u64, Handle)>,
    },
}

#[derive(Default)]
struct State {
    list: Option<Rd>,
    nodes: BTreeMap<Rd, Node>,
    /// Drafts made so far, which names the next: the count `:buffers`
    /// will want, and not the rd modules/text names a Buffer by.
    made: u64,
    retaining: Option<Rd>,
    leases: BTreeMap<u64, Rd>,
    next_lease: u64,
    eligibility: Option<overwrite::Eligibility>,
    flush_cursor: Option<Rd>,
    save_cursor: Option<Rd>,
    frozen_credit: Credit,
    next_command: u64,
    commands: BTreeMap<Token, Rd>,
}

/// The drafts, and the list that makes them.
pub struct Buffers {
    /// The list, the draft's apis, then the tokens child's declaration.
    decls: [Decl; 8],
    hashes: [Hash; 8],
    notices: Rc<syntax::Notices>,
    host: Weak<Host>,
    state: RefCell<State>,
}

impl Buffers {
    pub(crate) fn deferred_call(&self, rd: Rd, api: Hash, method: u16) -> bool {
        api == history::hash()
            && matches!(method, 2 | 3)
            && matches!(
                self.state.borrow().nodes.get(&rd),
                Some(Node::Draft(_))
            )
    }

    pub(crate) fn new(host: Weak<Host>) -> Self {
        let decls = [
            buffers::decl(),
            text::decl(),
            history::decl(),
            publish::decl(),
            draft::decl(),
            readback::decl(),
            view::decl(),
            pages::decl(),
        ];
        let hashes = decls.each_ref().map(Decl::hash);
        Self {
            decls,
            hashes,
            host,
            state: RefCell::new(State::default()),
            notices: Rc::default(),
        }
    }

    /// `/self/dev/buffers` under `home`, which the Module's `start`
    /// registers it by.
    pub(crate) fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let apis = core::slice::from_ref(&self.decls[0]);
        let rd = self.add(ctx, home, "buffers", NODE, apis, Node::List)?;
        self.state.borrow_mut().list = Some(rd);
        Ok(())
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
        let rd = ctx.register(ME, parent, Some(name))?;
        ctx.report(rd, flags, apis)?;
        self.state.borrow_mut().nodes.insert(rd, node);
        Ok(rd)
    }

    /// The draft over the server Buffer `over`, made now if this
    /// Client holds none: the Buffer read whole and its history taken,
    /// which is what a flush counts from.
    fn drafted(
        &self,
        ctx: &dyn Calls,
        over: Rd,
        source: Option<Rd>,
    ) -> Result<Rd, Error> {
        if let Some(rd) = self.held(over) {
            return Ok(rd);
        }
        let source = if source.is_some() && source != Some(over) {
            let pointer = ops::lookup(ctx, over, "source")?;
            Some(reovim_sdk::decode(&ops::bytes(ctx, pointer)?)?)
        } else {
            source
        };
        let readonly = !ops::info(ctx, over)?.flags.contains(Flags::WRITE);
        let rights = if readonly {
            Rights::READ
        } else {
            Rights::READ.union(Rights::WRITE)
        };
        let h = ctx.open(over, rights)?;
        // The handle is the draft's, and there is no draft but the one
        // below: no path out of here leaves it open.
        self.kept(ctx, over, source, h).inspect_err(|_| ops::shut(ctx, &[h]))
    }

    /// The draft the open stands on: the rd it is registered at, the
    /// children below it, and the state that names it.
    fn kept(
        &self,
        mut ctx: &dyn Calls,
        over: Rd,
        source: Option<Rd>,
        h: Handle,
    ) -> Result<Rd, Error> {
        let list = self.state.borrow().list.ok_or(Error::Invalid)?;
        let info = ops::info(ctx, over)?;
        let byte_source = info.apis.contains(&bytes::hash())
            && !info.apis.contains(&text::hash());
        let paging = paging::admit(ctx, h, &info.apis)?;
        let bytes = presentation(ctx, h, byte_source, paging.as_ref())?;
        let versioned = info.apis.contains(&history::hash());
        let tree =
            versioned.then(|| history::Call(&mut ctx, h).tree()).transpose()?;
        let readback = info.apis.contains(&readback::hash());
        let raw = info.apis.contains(&reovim_text_api::bytes::hash());
        if readback {
            core::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
        }
        let name = {
            let mut s = self.state.borrow_mut();
            s.made += 1;
            (s.made - 1).to_string()
        };
        let syntax = if tree.is_some() && !byte_source && paging.is_none() {
            Syntax::for_source(ctx, source, over, h, &self.notices)?
                .map(Box::new)
        } else {
            None
        };
        let has_syntax = syntax.is_some();
        let pending = Vec::new();
        let draft = Draft {
            over,
            h,
            source,
            bytes: Rc::new(bytes),
            generation: 1,
            byte_source,
            paging,
            inherited: tree.as_ref().and_then(inherited),
            tree,
            pending,
            working: None,
            stale: None,
            automatic_eol: None,
            readback,
            raw,
            corrections: None,
            syntax,
            flush: None,
            queued: VecDeque::new(),
            freeze: Freeze::Idle,
            flush_error: None,
            flush_notice: None,
            command: None,
        };
        let mut apis = self.decls[1..5 + usize::from(readback)].to_vec();
        if !versioned {
            apis.retain(|d| d.hash() != history::hash());
        }
        if info.apis.contains(&reovim_text_api::write_guard::hash()) {
            apis.push(reovim_text_api::write_guard::decl());
        }
        if info.apis.contains(&reovim_text_api::recovery::hash()) {
            apis.push(reovim_client_api::outside::decl());
        }
        if byte_source {
            apis.retain(|d| d.hash() != text::hash());
        }
        if self::paging::present(&draft) {
            apis.push(self.decls[7].clone());
        }
        let rd = self.add(ctx, list, &name, NODE, &apis, Node::Draft(draft))?;
        if has_syntax {
            self.add(
                ctx,
                rd,
                "tokens",
                Flags::READ,
                &self.decls[6..7],
                Node::Tokens(rd),
            )?;
            self.add(
                ctx,
                rd,
                "syntax",
                Flags::READ,
                &self.decls[6..7],
                Node::Syntax(rd),
            )?;
        }
        self.attach_identity(ctx, rd, over, source, info.flags)?;
        Ok(rd)
    }

    /// The draft and the children below it, out of the table: what
    /// `close` forgets before the tree does.
    fn forgotten(&self, draft: Rd, below: &[Rd]) -> Option<Handle> {
        let mut s = self.state.borrow_mut();
        let requests = match s.nodes.remove(&draft) {
            Some(Node::Draft(draft)) => {
                s.frozen_credit.release_draft(&draft);
                flushing::abandoned(&draft)
            }
            _ => Vec::new(),
        };
        let held = ownership::remove_children(&mut s, below);
        drop(s);
        self.abandon_requests(requests);
        held
    }

    /// The draft over `over`, where this Client holds one.
    fn held(&self, over: Rd) -> Option<Rd> {
        let same = |(rd, node): (&Rd, &Node)| match node {
            Node::Draft(draft) => (draft.over == over).then_some(*rd),
            Node::List
            | Node::Pointer(_)
            | Node::Syntax(_)
            | Node::Tokens(_)
            | Node::Owner { .. }
            | Node::Save(_)
            | Node::Refresh(_) => None,
        };
        self.state.borrow().nodes.iter().find_map(same)
    }

    /// `f` over the draft `rd`: the one place this Driver's state is
    /// reached, and the borrow is gone before the answer is used, a
    /// caller of it being free to submit.
    fn on<T>(
        &self,
        rd: Rd,
        f: impl FnOnce(&mut Draft) -> T,
    ) -> Result<T, Error> {
        let mut s = self.state.borrow_mut();
        Ok(f(drafted(&mut s, rd)?))
    }

    /// Take the syntax state out before any call can re-enter the Host.
    fn syntax(&self, rd: Rd, f: impl FnOnce(&mut Syntax)) -> Result<(), Error> {
        let Some(mut syntax) = self.on(rd, |draft| draft.syntax.take())? else {
            return Ok(());
        };
        f(&mut syntax);
        self.on(rd, |draft| draft.syntax = Some(syntax))
    }

    fn refresh(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.syntax(rd, |syntax| syntax.refresh(ctx))
    }

    fn writable(&self, rd: Rd) -> Result<(), Error> {
        self.on(rd, |draft| draft.tree.is_some())?
            .then_some(())
            .ok_or(Error::Denied)
    }

    /// The handle this Driver holds on the draft's server Buffer.
    fn handle(&self, rd: Rd) -> Result<Handle, Error> {
        self.on(rd, |draft| draft.h)
    }

    /// `edits` into the draft `rd` as part of the pending revision:
    /// stale first, then the budget, then the bytes, then one local
    /// Modify, which is what makes the screen follow.
    ///
    /// `expected` is the revision the caller saw, 0 for any, and one
    /// that is not what [`Draft::tree`] reports is `Stale`.
    fn edited(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        edits: &[text::Edit],
    ) -> Result<(), Error> {
        if self.on(rd, |draft| draft.command.is_some())? {
            return Err(Error::Busy);
        }
        if self.on(rd, |draft| draft.stale.is_some())? {
            return Err(Error::Stale);
        }
        if self.on(rd, |draft| draft.byte_source)? {
            return Err(Error::Denied);
        }
        self.on(rd, |draft| draft.revision())??;
        self.paged_edits(ctx, rd, edits)?;
        let more = edits.len();
        let bytes = edits.iter().map(|edit| edit.text.len()).sum();
        let overflow = self.reserve_pending(ctx, rd, more, bytes)?;
        let mut s = self.state.borrow_mut();
        let draft = drafted(&mut s, rd)?;
        if expected != 0 && expected != draft.revision()? {
            return Err(Error::Stale);
        }
        // The edits are all or nothing, so they land on a copy first,
        // as modules/text lands one `replace_many`.
        let next = draft.edited_bytes(edits)?;
        let mut working = draft.working.clone();
        for edit in edits {
            let local = paging::local(draft, edit)?;
            let at = usize::try_from(local.at).map_err(|_| Error::Invalid)?;
            let log = working
                .get_or_insert_with(|| Working::new(draft.bytes.clone(), at));
            log.edit(local.at, local.len, local.text.len())?;
        }
        draft.content(next)?;
        draft.automatic_eol = None;
        draft.working = working;
        if overflow && let Some(log) = draft.working.as_mut() {
            log.overflow = true;
        }
        if !draft.working.as_ref().is_some_and(|log| log.overflow) {
            draft.pending.extend_from_slice(edits);
        }
        if draft.freeze == Freeze::Paused {
            draft.freeze = Freeze::Idle;
        }
        // The borrow is gone before the Modify: what a watcher does
        // with it re-enters this Host.
        drop(s);
        self.syntax(rd, |syntax| syntax.feed(ctx, edits))?;
        ctx.changed(rd, Kind::Modify)
    }

    fn reserve_pending(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: usize,
        bytes: usize,
    ) -> Result<bool, Error> {
        if self.on(rd, |draft| !draft.over_budget(edits, bytes))? {
            return Ok(false);
        }
        match self.flushed(ctx, rd) {
            Ok(()) | Err(Error::NoSpace) => {}
            Err(error) => return Err(error),
        }
        self.on(rd, |draft| draft.overflow(edits, bytes))
    }

    /// The pending revision as one `replace_many` on `over`. A draft
    /// already `stale` answers so before `pending` is even read, so no
    /// message goes; nothing pending otherwise is nothing at all.
    /// Empty syncs leave syntax and cached viewports alone: no source write
    /// needs acknowledgement. Every real flush refreshes before more edits.
    fn flushed(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.orphaned_history(ctx, rd)?;
        if self.on(rd, |draft| draft.stale.is_some())? {
            return Err(Error::Stale);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        if host.in_frame()
            || self.on(rd, |draft| {
                draft.flush.is_some()
                    || draft.working.as_ref().is_some_and(|log| log.overflow)
            })?
        {
            return self.flush_owned(ctx, rd);
        }
        // Nothing of the borrow outlives the call: it goes down the
        // wire, and what it answers is put back in a borrow of its own.
        let Some((h, expected, edits)) = self.pending(rd)? else {
            return Ok(());
        };
        match sent(ctx, h, expected, &edits) {
            Ok(()) => {
                self.landed(ctx, rd)?;
                self.refresh(ctx, rd)
            }
            // Retain the accepted image until explicit recovery.
            Err(Error::Stale) => {
                self.on(rd, |draft| draft.stale = Some(Conflict::Concurrent))?;
                self.retire_eol(ctx, rd)?;
                self.syntax(rd, |syntax| syntax.retire(ctx))?;
                Err(Error::Stale)
            }
            Err(other) => Err(other),
        }
    }

    /// What a flush sends, and nothing where nothing is pending: the
    /// handle, the revision the edits are taken against, and the edits.
    fn pending(
        &self,
        rd: Rd,
    ) -> Result<Option<(Handle, u64, Vec<text::Edit>)>, Error> {
        self.on(rd, |draft| {
            draft
                .tree
                .as_ref()
                .filter(|_| !draft.pending.is_empty())
                .map(|tree| (draft.h, tree.head, draft.pending.clone()))
        })
    }

    /// The revision the server just made, which is the one the draft
    /// has been reporting: the prediction, kept.
    fn landed(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.on(rd, |draft| draft.readback)? {
            return self.canonical(ctx, rd);
        }
        self.on(rd, |draft| {
            draft.tree = Some(draft.tree()?);
            draft.pending.clear();
            draft.working = None;
            Ok(())
        })?
    }

    /// The head is what a save just stored, as the server marks it:
    /// what makes `head != published` false until the next edit.
    fn published(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.on(rd, |draft| {
            let tree = draft.tree.as_mut().ok_or(Error::Denied)?;
            tree.published = tree.head;
            Ok(())
        })??;
        ctx.changed(rd, Kind::Modify)
    }

    /// The server's truth, whole: the Buffer read and its history
    /// taken, and nothing of the draft's own left over, `stale`
    /// included. The bytes moved under whoever reads them, so the
    /// Modify says so; the borrow is gone before it, what a watcher
    /// does with it re-entering this Host.
    fn reread(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        h: Handle,
    ) -> Result<(), Error> {
        let (byte_source, page) = self.on(rd, |draft| {
            (draft.byte_source, draft.paging.as_ref().map(|page| page.first))
        })?;
        let paging = paging::reload(ctx, h, page)?;
        let bytes = presentation(ctx, h, byte_source, paging.as_ref())?;
        let versioned = self.on(rd, |draft| draft.tree.is_some())?;
        let tree =
            versioned.then(|| history::Call(&mut ctx, h).tree()).transpose()?;
        self.on(rd, |draft| {
            draft.refreshed(bytes, paging)?;
            draft.replace_tree(tree);
            draft.pending.clear();
            draft.working = None;
            draft.stale = None;
            draft.flush_notice = None;
            Ok(())
        })??;
        self.clear_flush(rd)?;
        self.syntax(rd, |syntax| syntax.retire(ctx))?;
        ctx.changed(rd, Kind::Modify)
    }

    /// Head one revision back or on: what is pending goes down first,
    /// the move is the server's, and the draft takes the head it left.
    /// The end of the history is the server's `Invalid`, as a caller
    /// of a Buffer already reads it.
    fn walked(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        back: bool,
    ) -> Result<(), Error> {
        if self.on(rd, |draft| draft.command.is_some())? {
            return Err(Error::Busy);
        }
        self.writable(rd)?;
        self.flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        let mut call = history::Call(&mut ctx, h);
        if back { call.undo() } else { call.redo() }?;
        self.reread(ctx, rd, h)
    }

    /// What a `save_as` may have made of the draft: one over nothing
    /// whose Buffer gained a `source` child goes on as that rd's,
    /// published there and naming it under a `source` child of its
    /// own, which is what keeps the name of what a window shows right.
    /// One that had a source has written a copy and is no more saved
    /// than it was, as the server has it.
    fn adopted(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
        revision: u64,
    ) -> Result<(), Error> {
        let over =
            self.on(rd, |draft| draft.source.is_none().then_some(draft.over))?;
        let Some(over) = over else { return Ok(()) };
        if ops::lookup(ctx, over, "source").is_err() {
            return Ok(());
        }
        let h = self.handle(rd)?;
        let syntax =
            Syntax::for_source(ctx, Some(target), over, h, &self.notices)?;
        self.adopted_with(ctx, rd, target, revision, syntax)
    }

    fn adopted_with(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
        revision: u64,
        syntax: Option<Syntax>,
    ) -> Result<(), Error> {
        self.on(rd, |draft| draft.source = Some(target))?;
        self.on(rd, |draft| draft.published(revision))??;
        ctx.changed(rd, Kind::Modify)?;
        let pointer = Node::Pointer(target);
        self.add(ctx, rd, "source", Flags::READ, &[], pointer)?;
        self.sourced(ctx, rd)?;
        if syntax.is_some() {
            self.add(
                ctx,
                rd,
                "tokens",
                Flags::READ,
                &self.decls[6..7],
                Node::Tokens(rd),
            )?;
            self.add(
                ctx,
                rd,
                "syntax",
                Flags::READ,
                &self.decls[6..7],
                Node::Syntax(rd),
            )?;
        }
        self.on(rd, |draft| draft.syntax = syntax.map(Box::new))
    }

    /// The draft's bytes, or the rd an `over` or a `source` names.
    fn reading(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let paged =
            self.on(rd, |draft| draft.paging.is_some()).unwrap_or(false);
        if paged {
            return self.paged_bytes(ctx, rd, at, len);
        }
        let s = self.state.borrow();
        match s.nodes.get(&rd) {
            Some(Node::Draft(draft)) => Ok(part(&draft.bytes, at, len)),
            Some(Node::Pointer(named)) => Ok(part(&encode(named), at, len)),
            Some(Node::Owner { owner, .. }) => {
                Ok(part(&encode(owner), at, len))
            }
            _ => Err(Error::Unsupported),
        }
    }

    /// The draft from `at` becomes `buf` and ends there, as one more
    /// edit of the pending revision.
    fn writing(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        buf: &[u8],
    ) -> Result<usize, Error> {
        if matches!(
            self.state.borrow().nodes.get(&rd),
            Some(Node::Owner { .. })
        ) {
            return self.claim(ctx, rd, at, buf);
        }
        let text = core::str::from_utf8(buf).map_err(|_| Error::Invalid)?;
        let end = self.on(rd, |draft| draft.bytes.len() as u64)?;
        let len = end - at.min(end);
        let edit = text::Edit { at, len, text: text.to_string() };
        self.edited(ctx, rd, 0, &[edit])?;
        Ok(buf.len())
    }

    /// The api `api` on `rd`: the list's own, or one of the four a
    /// draft offers.
    fn called(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let [list, text, history, publish, draft, readback, view, pages] =
            self.hashes;
        if api == reovim_client_api::outside::hash() {
            return reovim_client_api::outside::dispatch(
                self, ctx, rd, number, input,
            );
        }
        if api == reovim_text_api::write_guard::hash() {
            return reovim_text_api::write_guard::dispatch(
                self, ctx, rd, number, input,
            );
        }
        match api {
            a if a == list => buffers::dispatch(self, ctx, rd, number, input),
            a if a == text => text::dispatch(self, ctx, rd, number, input),
            a if a == history => {
                history::dispatch(self, ctx, rd, number, input)
            }
            a if a == publish => {
                publish::dispatch(self, ctx, rd, number, input)
            }
            a if a == draft => draft::dispatch(self, ctx, rd, number, input),
            a if a == readback => {
                readback::dispatch(self, ctx, rd, number, input)
            }
            a if a == view => view::dispatch(self, ctx, rd, number, input),
            a if a == pages => pages::dispatch(self, ctx, rd, number, input),
            _ => Err(Error::Unsupported),
        }
    }
}

impl reovim_text_api::write_guard::Api for Buffers {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, expected, None, true)
    }

    fn write_partial(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        reovim_text_api::write_guard::Call(&mut ctx, self.handle(rd)?)
            .write_partial(bytes)
    }
}

impl buffers::Api for Buffers {
    fn open(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        let over = buffer(ctx, Some(source))?;
        self.drafted(ctx, over, Some(source))
    }

    fn scratch(&self, ctx: &dyn Calls, _: Rd) -> Result<Rd, Error> {
        let over = buffer(ctx, None)?;
        self.drafted(ctx, over, None)
    }

    /// The end of the draft and not of what was typed into it: what is
    /// pending goes down as one revision first, and then the rd, the
    /// children below it and the handle all go. The Buffer stays,
    /// modules/text having no way to free one. A `stale` draft closes
    /// the same way and answers `Stale`, as it answers any refused
    /// flush: what was typed did not go down.
    ///
    /// Every step runs whatever the one before answered, so a draft
    /// that is closing is closed whatever fails; the first error is
    /// what the caller is told.
    fn close(&self, ctx: &dyn Calls, _: Rd, draft: Rd) -> Result<(), Error> {
        let h = self.handle(draft)?;
        let sent = self.flushed(ctx, draft);
        if self.on(draft, |draft| draft.flush_status().pending)? {
            return sent.and(Err(Error::Busy));
        }
        let saves = self.close_saves(ctx, draft);
        let refreshes = self.close_refreshes(ctx, draft);
        self.syntax(draft, |syntax| syntax.retire(ctx))?;
        let below = ops::children(ctx, draft);
        let lease = self.forgotten(draft, below.as_deref().unwrap_or(&[]));
        let released = lease.map_or(Ok(()), |h| ops::close(ctx, h));
        let gone = ctx.unregister(draft);
        let closed = ops::close(ctx, h);
        sent.and(saves)
            .and(refreshes)
            .and(below)
            .and(released)
            .and(gone)
            .and(closed)
    }
}

impl text::Api for Buffers {
    fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edit: text::Edit,
    ) -> Result<(), Error> {
        self.edited(ctx, rd, 0, &[edit])
    }

    fn replace_many(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        many: text::Many,
    ) -> Result<(), Error> {
        self.edited(ctx, rd, many.expected, &many.edits)
    }
}

impl history::Api for Buffers {
    fn tree(&self, _: &dyn Calls, rd: Rd) -> Result<history::Tree, Error> {
        self.on(rd, |draft| draft.tree())?
    }

    /// `Unsupported`: what walks a history by revision is an undo tree
    /// over the server Buffer, which a caller reaches through `over`.
    fn goto(&self, _: &dyn Calls, rd: Rd, _: u64) -> Result<(), Error> {
        self.writable(rd)?;
        Err(Error::Unsupported)
    }

    fn undo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.walked(ctx, rd, true)
    }

    fn redo(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.walked(ctx, rd, false)
    }
}

impl publish::Api for Buffers {
    fn start_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, expected, None, false)
    }

    fn start_save_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: publish::SaveAs,
    ) -> Result<Rd, Error> {
        self.start_saving(
            ctx,
            rd,
            request.expected,
            Some(request.target),
            false,
        )
    }

    fn save(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.writable(rd)?;
        self.saving_idle(ctx, rd)?;
        self.flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        publish::Call(&mut ctx, h).save()?;
        self.published(ctx, rd)
    }

    fn save_as(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
    ) -> Result<(), Error> {
        if self.disposable(ctx, rd) {
            return Err(Error::Unsupported);
        }
        self.writable(rd)?;
        self.saving_idle(ctx, rd)?;
        self.flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        publish::Call(&mut ctx, h).save_as(target)?;
        self.adopted(ctx, rd, target, self.on(rd, |draft| draft.revision())??)
    }
}

impl draft::Api for Buffers {
    fn refresh(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_refresh(ctx, rd, expected, false)
    }

    fn replace_pending(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        change: draft::PendingEdit,
    ) -> Result<(), Error> {
        self.pending_replace(
            ctx,
            rd,
            change.expected_generation,
            text::Edit { at: change.at, len: change.len, text: change.text },
        )
    }

    fn status(&self, _: &dyn Calls, rd: Rd) -> Result<draft::Status, Error> {
        self.on(rd, |draft| draft.flush_status())
    }

    fn cancel(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.cancel_flush(ctx, rd)
    }

    fn generation(&self, _: &dyn Calls, rd: Rd) -> Result<u64, Error> {
        self.on(rd, |draft| draft.generation)
    }

    fn reserve(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: u32,
    ) -> Result<(), Error> {
        let edits = usize::try_from(edits).map_err(|_| Error::Invalid)?;
        if edits == 0 || edits > EDITS {
            return Err(Error::Invalid);
        }
        if self.on(rd, |draft| draft.stale.is_some())? {
            return Err(Error::Stale);
        }
        self.reserve_pending(ctx, rd, edits, 0).map(|_| ())
    }

    fn sync(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.flushed(ctx, rd)
    }

    /// The other way out of `Stale`: the server's head, whole,
    /// whatever was pending dropped and `stale` cleared with it.
    fn reload(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let h = self.handle(rd)?;
        self.reread(ctx, rd, h)?;
        self.syntax(rd, Syntax::retry)
    }
}

impl Buffers {
    fn exact<T>(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        query: impl FnOnce(&mut &dyn Calls, Handle) -> Result<(u64, T), Error>,
    ) -> Result<(T, u64), Error> {
        let draft = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Syntax(draft)) => *draft,
            _ => return Err(Error::Unsupported),
        };
        let length = self.on(draft, |draft| draft.length())?;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let mut answer = Err(Error::Unsupported);
        self.syntax(draft, |syntax| {
            let bytes = || self.on(draft, |draft| draft.bytes.as_ref().clone());
            answer = syntax.exact(&mut ctx, &host, bytes, query);
        })?;
        answer.map(|answer| (answer, length))
    }
}

impl view::Api for Buffers {
    fn decorations(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Decorations, Error> {
        let (answer, length) = self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).decorations(range.clone())?;
            Ok((answer.generation, answer))
        })?;
        geometry::spans(
            answer.items.iter().map(|item| (item.at, item.len)),
            &range,
            length,
        )?;
        Ok(answer)
    }

    fn folds(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Folds, Error> {
        let (answer, length) = self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).folds(range.clone())?;
            Ok((answer.generation, answer))
        })?;
        geometry::spans(
            answer.items.iter().map(|item| (item.at, item.len)),
            &range,
            length,
        )?;
        Ok(answer)
    }

    fn indent(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        args: view::IndentAt,
    ) -> Result<view::Indent, Error> {
        self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).indent(args)?;
            Ok((answer.generation, answer))
        })
        .map(|(answer, _)| answer)
    }

    fn language(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
    ) -> Result<view::Language, Error> {
        self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).language(at)?;
            Ok((answer.generation, answer))
        })
        .map(|(answer, _)| answer)
    }

    fn objects(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Objects, Error> {
        let (answer, length) = self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).objects(range.clone())?;
            Ok((answer.generation, answer))
        })?;
        geometry::spans(
            answer.items.iter().map(|item| (item.at, item.len)),
            &range,
            length,
        )?;
        Ok(answer)
    }

    fn tokens(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        range: view::Range,
    ) -> Result<view::Tokens, Error> {
        let draft = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Tokens(draft) | Node::Syntax(draft)) => *draft,
            _ => return Err(Error::Unsupported),
        };
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let mut answer = Err(Error::Unsupported);
        self.syntax(draft, |syntax| {
            let bytes = || self.on(draft, |draft| draft.bytes.as_ref().clone());
            answer = syntax.tokens(ctx, &host, bytes, range);
        })?;
        answer
    }

    fn node(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
    ) -> Result<view::Nodes, Error> {
        let (answer, length) = self.exact(ctx, rd, |ctx, h| {
            let answer = view::Call(ctx, h).node(at)?;
            Ok((answer.generation, answer))
        })?;
        geometry::nodes(&answer.items, at, length)?;
        Ok(answer)
    }

    fn edit(&self, _: &dyn Calls, _: Rd, _: view::Edit) -> Result<u64, Error> {
        Err(Error::Unsupported)
    }
}

impl Driver for Buffers {
    /// The rd itself, as modules/text's Buffer does: nothing a draft
    /// holds is one handle's.
    fn open(&self, ctx: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        self.orphaned_history(ctx, rd).and_then(|()| self.opened(rd)).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if let Some(answer) = self.notices.stream.read(Rd(h), at, len) {
            return answer.into();
        }
        if matches!(
            self.state.borrow().nodes.get(&Rd(h)),
            Some(Node::Refresh(_))
        ) {
            return self.source_refreshed(ctx, Rd(h), at, len).into();
        }
        if matches!(self.state.borrow().nodes.get(&Rd(h)), Some(Node::Save(_)))
        {
            return self.saved(ctx, Rd(h), at, len).into();
        }
        self.reading(ctx, Rd(h), at, len).into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        self.writing(ctx, Rd(h), at, buf).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        if matches!(
            self.state.borrow().nodes.get(&Rd(h)),
            Some(Node::Refresh(_))
        ) {
            return self.close_refresh(ctx, Rd(h)).into();
        }
        if matches!(self.state.borrow().nodes.get(&Rd(h)), Some(Node::Save(_)))
        {
            return self.close_save(ctx, Rd(h)).into();
        }
        let owned = self.state.borrow_mut().leases.remove(&h);
        owned
            .map_or(Ok(()), |draft| {
                buffers::Api::close(self, ctx, draft, draft)
            })
            .into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == history::hash()
            && matches!(method, 2 | 3)
            && self.host.upgrade().is_some_and(|host| host.in_frame())
        {
            return self.start_history(ctx, Rd(h), method, input);
        }
        self.called(ctx, Rd(h), api, method, input).into()
    }
}

/// The draft `rd` is, or `Unsupported` for any other rd of this
/// Driver's.
fn drafted(s: &mut State, rd: Rd) -> Result<&mut Draft, Error> {
    match s.nodes.get_mut(&rd) {
        Some(Node::Draft(draft)) => Ok(draft),
        _ => Err(Error::Unsupported),
    }
}

/// A Buffer of the server's over `source`, or over nothing: the rd a
/// draft stands on.
fn buffer(mut ctx: &dyn Calls, source: Option<Rd>) -> Result<Rd, Error> {
    if let Some(source) = source {
        let info = ops::info(ctx, source)?;
        if info.flags.contains(Flags::READ)
            && !info.flags.contains(Flags::WRITE)
        {
            return Ok(source);
        }
        let apis = info.apis;
        if [history::hash(), publish::hash()]
            .iter()
            .all(|api| apis.contains(api))
            && (apis.contains(&text::hash()) || apis.contains(&bytes::hash()))
        {
            return Ok(source);
        }
    }
    let opener = cell::resolve(ctx, ROOT, TEXT)?;
    let h = ctx.open(opener, Rights::WRITE)?;
    let mut call = text_open::Call(&mut ctx, h);
    let buffer = match source {
        Some(source) => call.open(source),
        None => call.new(),
    };
    ops::close(ctx, h)?;
    buffer
}

/// `edits` as one state on the server, taken against `expected`: one
/// wire message, whatever a session typed.
fn sent(
    mut ctx: &dyn Calls,
    h: Handle,
    expected: u64,
    edits: &[text::Edit],
) -> Result<(), Error> {
    let many = text::Many { expected, edits: edits.to_vec() };
    text::Call(&mut ctx, h).replace_many(many)
}
