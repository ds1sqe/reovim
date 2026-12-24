//! The room for retained texts and patches, and what gives way in it.
//!
//! Undo is all that is ever given up. Each open text brings room for
//! four of its size: the saved text, the one shown, the one a change
//! makes and one more to go back to. So a file that opens can be edited,
//! however large it is and however many are open beside it.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use reovim_kernel_interface::{Error, Rd};

use crate::resident::EAGER_BYTES;
use crate::{Node, Text};

/// The largest file that opens as a text.
const LARGEST: usize = 64 << 20;
const _: () = assert!(LARGEST as u64 == EAGER_BYTES);

/// How many texts of its size each open text has room for.
const TEXTS: usize = 4;

/// The most bytes the texts of all Buffers may have together when one
/// is opened or read again.
const OPEN: usize = 4 * LARGEST;

/// The bytes held across every state of every Buffer while the open
/// texts are no larger together than one file may be: that is where most
/// undo has room. Past it every byte open brings [`TEXTS`] more, up to
/// 1 GiB with [`OPEN`] bytes. Beside them a change has the text it is
/// making, and a save the one it writes.
pub const HELD: usize = TEXTS * LARGEST;

/// The bytes a node's text needs at a time: the larger of the one shown
/// and the saved one, both of which stay.
fn size(node: &Node) -> usize {
    let Node::Buffer { history, .. } = node else { return 0 };
    let texts = [history.draft(), history.published_bytes()];
    texts.into_iter().flatten().map(<[u8]>::len).max().unwrap_or(0)
}

/// What one Buffer can give up: its states free to go with their
/// bytes, the oldest first.
struct Undo {
    buffer: Rd,
    states: VecDeque<(u64, usize)>,
    bytes: usize,
}

impl Text {
    /// `NoSpace` when a text of `len` bytes, in place of the one
    /// `instead` has, would take the open texts past [`OPEN`].
    pub(crate) fn admitted(
        &self,
        len: usize,
        instead: Option<Rd>,
    ) -> Result<(), Error> {
        let state = self.state.borrow();
        let others = state.nodes.iter().filter(|(rd, _)| Some(**rd) != instead);
        let open: usize = others.map(|(_, node)| size(node)).sum();
        if open + len > OPEN { Err(Error::NoSpace) } else { Ok(()) }
    }

    /// The bytes that may still be held.
    pub(crate) fn left(&self) -> usize {
        let state = self.state.borrow();
        let open: usize = state.nodes.values().map(size).sum();
        let more = open.min(OPEN).saturating_sub(LARGEST);
        (self.limit + TEXTS * more).saturating_sub(state.held)
    }

    /// Room for `need` more bytes. Where the budget is short of it, old
    /// states go, each time the oldest of the Buffer with the most to
    /// give: a large file's undo makes way before a small one's.
    /// `NoSpace`, with nothing dropped, when all of them are too few.
    ///
    /// `own` is the Buffer whose next state the room is for.
    pub(crate) fn make_room(
        &self,
        need: usize,
        own: Option<Rd>,
    ) -> Result<(), Error> {
        let going = self.going(need, own)?;
        let mut state = self.state.borrow_mut();
        for (buffer, revision) in going {
            let freed = match state.nodes.get_mut(&buffer) {
                Some(Node::Buffer { history, .. }) => history.dropped(revision),
                _ => 0,
            };
            state.held -= freed;
        }
        Ok(())
    }

    /// Whether [`Self::make_room`] would find it. Nothing is dropped.
    pub(crate) fn has_room(
        &self,
        need: usize,
        own: Option<Rd>,
    ) -> Result<(), Error> {
        self.going(need, own).map(|_| ())
    }

    fn going(
        &self,
        need: usize,
        own: Option<Rd>,
    ) -> Result<Vec<(Rd, u64)>, Error> {
        let mut short = need.saturating_sub(self.left());
        let mut going = Vec::new();
        if short == 0 {
            return Ok(going);
        }
        let mut undo = self.undo(own);
        while short != 0 {
            let most = undo.iter_mut().max_by_key(|undo| undo.bytes);
            let most = most.ok_or(Error::NoSpace)?;
            let (revision, bytes) =
                most.states.pop_front().ok_or(Error::NoSpace)?;
            most.bytes -= bytes;
            short = short.saturating_sub(bytes);
            going.push((most.buffer, revision));
        }
        Ok(going)
    }

    /// What each Buffer can give up. The newest state goes only in its
    /// `own` Buffer's change, whose new state is then the newest: a
    /// Client counts from it to know the number of the next one.
    fn undo(&self, own: Option<Rd>) -> Vec<Undo> {
        let state = self.state.borrow();
        let buffers = state.nodes.iter();
        buffers.map(|(rd, node)| self.undo_of(*rd, node, own)).collect()
    }

    fn undo_of(&self, buffer: Rd, node: &Node, own: Option<Rd>) -> Undo {
        let mut states = VecDeque::new();
        if let Node::Buffer { history, .. } = node {
            states = history.droppable(&self.kept(buffer));
            let newest = (own != Some(buffer)).then_some(history.newest());
            states.retain(|(revision, _)| Some(*revision) != newest);
        }
        let bytes = states.iter().map(|(_, bytes)| bytes).sum();
        Undo { buffer, states, bytes }
    }
}
