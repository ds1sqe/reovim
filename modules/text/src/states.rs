//! A Buffer's versioned state, as 01-core-runtime.md describes it: a
//! tree of stored states, a head and a published pointer. Nothing here
//! knows an rd or the Kernel.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::history::{Node, Tree};
use crate::pieces::{Patch, Pieces};
use reovim_kernel_interface::Error;

/// The most states one History keeps: the declared bound of `Tree`.
const STATES: usize = reovim_text_api::HISTORY_STATES as usize;

enum Value {
    Text(Vec<u8>),
    Bytes(Rc<Chain>),
}

/// A state's patches on its parent. Those of a dropped parent come
/// `before` them, one list shared by every child it had.
struct Chain {
    before: RefCell<Option<Rc<Self>>>,
    own: Vec<Patch>,
}

/// One stored state: its revision, its parent's (0 for none), the
/// method that made it, its retained value and the bytes a text gives
/// the budget back when it is dropped. Patches may live on before
/// those of the state's children, so [`freed`] says what they give.
struct State {
    id: u64,
    parent: u64,
    label: String,
    value: Value,
    abandoned: bool,
    charge: usize,
}

/// Revisions are numbered from 1 in the order made; 0 is "none". The
/// states are kept in that order, at most [`STATES`] of them, and the
/// number of a dropped one is never given again.
pub struct History {
    states: Vec<State>,
    #[cfg(feature = "test-counters")]
    pub(super) tree_builds: core::cell::Cell<u64>,
    head: u64,
    published: u64,
    pieces: Option<Pieces>,
    piece_slots: usize,
    /// The first state of the source a large text reads now. Older
    /// states are patches on bytes that are gone.
    source: u64,
}

impl History {
    /// The first state, labelled `label`, published.
    pub fn new(label: &str, bytes: Vec<u8>) -> Self {
        let first = State {
            id: 1,
            parent: 0,
            label: String::from(label),
            abandoned: false,
            charge: bytes.len(),
            value: Value::Text(bytes),
        };
        Self {
            states: alloc::vec![first],
            #[cfg(feature = "test-counters")]
            tree_builds: core::cell::Cell::new(0),
            head: 1,
            published: 1,
            pieces: None,
            piece_slots: 0,
            source: 1,
        }
    }

    fn index(&self, rev: u64) -> Option<usize> {
        self.states.binary_search_by_key(&rev, |state| state.id).ok()
    }

    fn state(&self, rev: u64) -> Option<&State> {
        self.index(rev).map(|index| &self.states[index])
    }

    pub fn published_bytes(&self) -> Result<&[u8], Error> {
        match self.state(self.published).map(|state| &state.value) {
            Some(Value::Text(bytes)) => Ok(bytes),
            _ => Err(Error::Unsupported),
        }
    }

    pub const fn published_revision(&self) -> u64 {
        self.published
    }

    /// The draft: the state at head.
    pub fn draft(&self) -> Result<&[u8], Error> {
        match self.state(self.head).map(|state| &state.value) {
            Some(Value::Text(bytes)) => Ok(bytes),
            _ => Err(Error::Unsupported),
        }
    }

    pub fn lazy(length: u64) -> Self {
        let first = State {
            id: 1,
            parent: 0,
            label: String::from("open"),
            abandoned: false,
            charge: 0,
            value: Value::Bytes(Chain::new(Vec::new())),
        };
        Self {
            states: alloc::vec![first],
            #[cfg(feature = "test-counters")]
            tree_builds: core::cell::Cell::new(0),
            head: 1,
            published: 1,
            pieces: Some(Pieces::new(length)),
            piece_slots: 2,
            source: 1,
        }
    }

    pub const fn pieces(&self) -> Option<&Pieces> {
        self.pieces.as_ref()
    }

    pub fn length(&self) -> u64 {
        self.pieces.as_ref().map_or_else(
            || self.draft().map_or(0, |bytes| bytes.len() as u64),
            Pieces::len,
        )
    }

    /// `patches` on head as a new child of it, whose content is
    /// `pieces`; head moves there. The bytes dropped states gave back.
    /// `NoSpace`, with nothing changed, for more pieces than the
    /// patches allow or where [`Self::push`] refuses.
    pub fn commit_bytes(
        &mut self,
        label: String,
        pieces: Pieces,
        patches: Vec<Patch>,
        kept: &[u64],
    ) -> Result<usize, Error> {
        let slots = self.piece_slots + 4 * patches.len();
        if pieces.slots() > slots {
            return Err(Error::NoSpace);
        }
        let value = Value::Bytes(Chain::new(patches));
        let freed = self.push(label, value, 0, 0, kept)?;
        self.piece_slots = slots;
        self.pieces = Some(pieces);
        Ok(freed)
    }

    pub const fn head(&self) -> u64 {
        self.head
    }

    /// `bytes` as a new child of head; head moves there. The budget
    /// holds `charge` bytes for it and is `short` bytes short of that.
    /// The bytes dropped states gave back, as [`Self::push`] answers.
    pub fn commit(
        &mut self,
        label: &str,
        bytes: Vec<u8>,
        charge: usize,
        short: usize,
        kept: &[u64],
    ) -> Result<usize, Error> {
        let label = String::from(label);
        self.push(label, Value::Text(bytes), charge, short, kept)
    }

    /// The one way a state is added: `value` as a new child of head,
    /// and head moves there.
    ///
    /// A full History, or a budget `short` bytes short, first drops
    /// its oldest states, never head, published or one of `kept` (what
    /// a running save or an open handle still needs). Answers the
    /// bytes they gave back; `NoSpace`, with nothing dropped, where
    /// they cannot make the room.
    fn push(
        &mut self,
        label: String,
        value: Value,
        charge: usize,
        short: usize,
        kept: &[u64],
    ) -> Result<usize, Error> {
        let going = self.oldest(short, kept)?;
        self.states.try_reserve(1).map_err(|_| Error::NoSpace)?;
        // The newest state can only go in the push that numbers its
        // successor, so one past it is a number never given before.
        let id = self.states.last().map_or(1, |state| state.id + 1);
        let freed = going.into_iter().map(|old| self.dropped(old)).sum();
        let parent = self.head;
        let abandoned = false;
        self.states.push(State { id, parent, label, value, abandoned, charge });
        self.head = id;
        Ok(freed)
    }

    /// The states a new one displaces, oldest first: one when the
    /// History is full, then those holding bytes until `short` is
    /// covered. `NoSpace` when the ones free to go do not make that
    /// room.
    fn oldest(
        &self,
        mut short: usize,
        kept: &[u64],
    ) -> Result<Vec<u64>, Error> {
        let mut full = self.states.len() >= STATES;
        if !full && short == 0 {
            return Ok(Vec::new());
        }
        let free = |state: &&State| {
            state.id != self.head
                && state.id != self.published
                && !kept.contains(&state.id)
        };
        let mut going = Vec::new();
        for state in self.states.iter().filter(free) {
            let goes = full || (short != 0 && state.charge != 0);
            full = false;
            short = short.saturating_sub(usize::from(goes) * state.charge);
            going.extend(goes.then_some(state.id));
        }
        if full || short != 0 {
            return Err(Error::NoSpace);
        }
        Ok(going)
    }

    /// State `rev` forgotten: each child hangs from its parent, and
    /// one kept as patches has these patches come before its own.
    /// The bytes the budget gets back.
    fn dropped(&mut self, rev: u64) -> usize {
        let Some(index) = self.index(rev) else { return 0 };
        let gone = self.states.remove(index);
        let children = self.states[index..].iter_mut();
        for child in children.filter(|state| state.parent == rev) {
            child.parent = gone.parent;
            child.abandoned |= gone.abandoned;
            child.value.follow(&gone.value);
        }
        match gone.value {
            Value::Text(_) => gone.charge,
            Value::Bytes(chain) => freed(chain),
        }
    }

    /// A large source read again shares no bytes with the one before, so
    /// its state starts a second tree that no walk leaves. Published, as
    /// the first one. The bytes dropped states gave back, as
    /// [`Self::push`] answers.
    pub fn reopen(&mut self, length: u64) -> Result<usize, Error> {
        let value = Value::Bytes(Chain::new(Vec::new()));
        let freed = self.push(String::from("refresh"), value, 0, 0, &[])?;
        if let Some(state) = self.states.last_mut() {
            state.parent = 0;
        }
        self.pieces = Some(Pieces::new(length));
        self.source = self.head;
        self.published = self.head;
        Ok(freed)
    }

    /// Head is what a `save` just stored.
    pub const fn published(&mut self) {
        self.published = self.head;
    }

    /// The exact revision whose snapshot completed a durable save.
    pub fn publish(
        &mut self,
        revision: u64,
    ) -> Result<(), reovim_kernel_interface::Error> {
        if self.state(revision).is_none() {
            return Err(reovim_kernel_interface::Error::Stale);
        }
        self.published = revision;
        Ok(())
    }

    /// Head to its parent; false at the first state.
    pub fn undo(&mut self) -> Result<bool, Error> {
        let parent = self.state(self.head).map_or(0, |state| state.parent);
        if parent == 0 {
            return Ok(false);
        }
        self.goto(parent)
    }

    /// Keep revision identities stable for other drafts and explicit goto.
    pub fn abandon(&mut self, target: u64) -> Result<bool, Error> {
        let child = self.branch_at(target);
        if !self.goto(target)? {
            return Ok(false);
        }
        if let Some(index) = child {
            self.states[index].abandoned = true;
        }
        Ok(true)
    }

    fn branch_at(&self, target: u64) -> Option<usize> {
        let mut revision = self.head;
        while self.state(revision)?.parent != target {
            revision = self.state(revision)?.parent;
        }
        self.index(revision)
    }

    /// Redo stops at an abandoned branch until a new child is made.
    pub fn redo(&mut self) -> Result<bool, Error> {
        let newest = self.states.iter().rfind(|s| s.parent == self.head);
        newest
            .filter(|state| !state.abandoned)
            .map(|state| state.id)
            .map_or(Ok(false), |revision| self.goto(revision))
    }

    fn ancestry(&self, mut revision: u64) -> Vec<u64> {
        let mut path = Vec::new();
        while let Some(state) = self.state(revision) {
            path.push(revision);
            revision = state.parent;
        }
        path
    }

    fn restored(&self, revision: u64) -> Result<Option<Pieces>, Error> {
        let Some(mut pieces) = self.pieces.clone() else { return Ok(None) };
        if revision < self.source {
            return Err(Error::Invalid);
        }
        let mut old = self.ancestry(self.head);
        let mut new = self.ancestry(revision);
        while old.last().is_some() && old.last() == new.last() {
            old.pop();
            new.pop();
        }
        for revision in old {
            self.restore_patches(&mut pieces, revision, false)?;
        }
        for revision in new.into_iter().rev() {
            self.restore_patches(&mut pieces, revision, true)?;
        }
        Ok(Some(pieces))
    }

    fn restore_patches(
        &self,
        pieces: &mut Pieces,
        revision: u64,
        forward: bool,
    ) -> Result<(), Error> {
        let Some(State { value: Value::Bytes(chain), .. }) =
            self.state(revision)
        else {
            return Err(Error::Invalid);
        };
        chain.restore(pieces, forward)
    }

    /// Head to `rev`; false for an unknown one.
    pub fn goto(&mut self, rev: u64) -> Result<bool, Error> {
        if self.state(rev).is_none() {
            return Ok(false);
        }
        let pieces = self.restored(rev)?;
        if pieces.as_ref().is_some_and(|parts| parts.slots() > self.piece_slots)
        {
            return Err(Error::NoSpace);
        }
        self.pieces = pieces;
        self.head = rev;
        Ok(true)
    }

    /// The declared `Tree`: the kept nodes in revision order, then
    /// head and published.
    pub fn tree(&self) -> Tree {
        let node = |state: &State| Node {
            id: state.id,
            parent: state.parent,
            label: state.label.clone(),
        };
        let nodes = self.states.iter().map(node).collect();
        #[cfg(feature = "test-counters")]
        self.tree_builds.set(self.tree_builds.get() + 1);
        Tree { nodes, head: self.head, published: self.published }
    }
}

impl Value {
    /// The state this value was made on is dropped. Patches are
    /// relative to it, so its own come first; a whole text stands
    /// alone.
    fn follow(&self, dropped: &Self) {
        if let (Self::Bytes(own), Self::Bytes(first)) = (self, dropped) {
            own.follow(first);
        }
    }
}

impl Chain {
    fn new(own: Vec<Patch>) -> Rc<Self> {
        Rc::new(Self { before: RefCell::new(None), own })
    }

    /// This chain and each one before it, the newest first.
    fn links(self: &Rc<Self>) -> Vec<Rc<Self>> {
        let earlier = |chain: &Rc<Self>| chain.before.borrow().clone();
        core::iter::successors(Some(self.clone()), earlier).collect()
    }

    /// `first` before every patch here. Another child of the same
    /// dropped states shares this chain's far end, and may have put
    /// `first` there already.
    // ponytail: each child walks its whole chain. Many children of one
    // state behind thousands of dropped ones would want its end kept.
    fn follow(self: &Rc<Self>, first: &Rc<Self>) {
        let links = self.links();
        if links.iter().any(|link| Rc::ptr_eq(link, first)) {
            return;
        }
        if let Some(end) = links.last() {
            end.before.replace(Some(first.clone()));
        }
    }

    fn restore(
        self: &Rc<Self>,
        pieces: &mut Pieces,
        forward: bool,
    ) -> Result<(), Error> {
        let mut links = self.links();
        if forward {
            links.reverse();
        }
        links.iter().try_for_each(|link| restore(&link.own, pieces, forward))
    }
}

/// `chain` and those before it that nothing else needs, freed: what
/// they cost the budget. A long history of drops is a long chain, so
/// this is a loop: one drop inside another would use up the stack.
fn freed(chain: Rc<Chain>) -> usize {
    let mut cost = 0;
    let mut next = Some(chain);
    while let Some(chain) = next.and_then(Rc::into_inner) {
        cost += History::byte_cost(&chain.own);
        next = chain.before.take();
    }
    cost
}

impl Drop for Chain {
    fn drop(&mut self) {
        self.before.take().map(freed);
    }
}

impl History {
    pub fn byte_cost(patches: &Vec<Patch>) -> usize {
        patches.iter().map(Patch::cost).sum::<usize>()
            + patches.capacity() * core::mem::size_of::<Patch>()
            + 2 * core::mem::size_of::<State>()
            + core::mem::size_of::<Chain>()
            + 16
    }
}

fn restore(
    patches: &[Patch],
    pieces: &mut Pieces,
    forward: bool,
) -> Result<(), Error> {
    if forward {
        for patch in patches {
            patch.forward(pieces)?;
        }
    } else {
        for patch in patches.iter().rev() {
            patch.backward(pieces)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
