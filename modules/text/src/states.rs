//! A Buffer's versioned state, as 01-core-runtime.md describes it: a
//! tree of stored states, a head and a published pointer. Nothing here
//! knows an rd or the Kernel.

use alloc::string::String;
use alloc::vec::Vec;

use crate::history::{Node, Tree};
use crate::pieces::{Patch, Pieces};
use reovim_kernel_interface::Error;

enum Value {
    Text(Vec<u8>),
    Bytes(Vec<Patch>),
}

/// One stored state: its parent's revision (0 for the first), the
/// method that made it and its retained value.
struct State {
    parent: u64,
    label: String,
    value: Value,
    abandoned: bool,
}

/// Revisions are numbered from 1 in the order made; 0 is "none".
pub struct History {
    states: Vec<State>,
    #[cfg(feature = "test-counters")]
    pub(super) tree_builds: core::cell::Cell<u64>,
    head: u64,
    published: u64,
    pieces: Option<Pieces>,
    piece_slots: usize,
}

impl History {
    /// The first state, labelled `label`, published.
    pub fn new(label: &str, bytes: Vec<u8>) -> Self {
        let first = State {
            parent: 0,
            label: String::from(label),
            abandoned: false,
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
        }
    }

    fn state(&self, rev: u64) -> Option<&State> {
        let index = usize::try_from(rev.checked_sub(1)?).ok()?;
        self.states.get(index)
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

    pub fn reserve_refresh(&mut self) -> Result<(), Error> {
        self.byte_room()?;
        self.states.try_reserve_exact(1).map_err(|_| Error::NoSpace)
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
            parent: 0,
            label: String::from("open"),
            abandoned: false,
            value: Value::Bytes(Vec::new()),
        };
        Self {
            states: alloc::vec![first],
            #[cfg(feature = "test-counters")]
            tree_builds: core::cell::Cell::new(0),
            head: 1,
            published: 1,
            pieces: Some(Pieces::new(length)),
            piece_slots: 2,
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

    pub const fn byte_room(&self) -> Result<(), Error> {
        if self.states.len() >= 4096 {
            return Err(Error::NoSpace);
        }
        Ok(())
    }

    pub fn reserve_byte_state(
        &mut self,
        slots: usize,
        patches: usize,
    ) -> Result<(), Error> {
        self.byte_room()?;
        if slots > self.piece_slots + 4 * patches {
            return Err(Error::NoSpace);
        }
        self.states.try_reserve_exact(1).map_err(|_| Error::NoSpace)
    }

    pub fn commit_bytes(
        &mut self,
        label: String,
        pieces: Pieces,
        patches: Vec<Patch>,
    ) {
        self.piece_slots += 4 * patches.len();
        self.states.push(State {
            parent: self.head,
            label,
            abandoned: false,
            value: Value::Bytes(patches),
        });
        self.pieces = Some(pieces);
        self.head = self.states.len() as u64;
    }

    pub const fn head(&self) -> u64 {
        self.head
    }

    /// `bytes` as a new child of head; head moves there.
    pub fn commit(&mut self, label: &str, bytes: Vec<u8>) {
        let label = String::from(label);
        self.states.push(State {
            parent: self.head,
            label,
            abandoned: false,
            value: Value::Text(bytes),
        });
        self.head = self.states.len() as u64;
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
        usize::try_from(revision - 1).ok()
    }

    /// Redo stops at an abandoned branch until a new child is made.
    pub fn redo(&mut self) -> Result<bool, Error> {
        let newest = self.states.iter().rposition(|s| s.parent == self.head);
        newest
            .filter(|&i| !self.states[i].abandoned)
            .map_or(Ok(false), |index| self.goto(index as u64 + 1))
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
        let Some(State { value: Value::Bytes(patches), .. }) =
            self.state(revision)
        else {
            return Err(Error::Invalid);
        };
        restore(patches, pieces, forward)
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

    /// The declared `Tree`: the nodes in revision order, then head
    /// and published.
    pub fn tree(&self) -> Tree {
        let node = |(index, state): (usize, &State)| Node {
            id: index as u64 + 1,
            parent: state.parent,
            label: state.label.clone(),
        };
        let nodes = self.states.iter().enumerate().map(node).collect();
        #[cfg(feature = "test-counters")]
        self.tree_builds.set(self.tree_builds.get() + 1);
        Tree { nodes, head: self.head, published: self.published }
    }
}

impl History {
    pub fn byte_cost(patches: &Vec<Patch>) -> usize {
        patches.iter().map(Patch::cost).sum::<usize>()
            + patches.capacity() * core::mem::size_of::<Patch>()
            + 2 * core::mem::size_of::<State>()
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
