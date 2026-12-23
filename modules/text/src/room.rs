//! The room for retained texts and patches, and what gives way in it.
//!
//! Undo is all that is ever given up. Each open text brings room for
//! four of its size: the saved text, the one shown, the one a change
//! makes and one more to go back to. So a file that opens can be edited,
//! however large it is and however many are open beside it.
//!
//! Only a text that nobody has open and that is saved goes whole, when
//! another needs its place: it can be read from its file again. One whose
//! file has changed since goes last. Two stay, as their text may be the
//! last copy and opening them again still shows it: one that was changed
//! and saved here before that, and one whose file cannot be read.

use alloc::collections::{BTreeSet, VecDeque};
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::ops;

use reovim_text_api::leaving;

use crate::resident::{self, EAGER_BYTES};
use crate::{Node, Text};

/// The largest file that opens as a text.
const LARGEST: usize = 64 << 20;
const _: () = assert!(LARGEST as u64 == EAGER_BYTES);

/// How many texts of its size each open text has room for.
const TEXTS: usize = 4;

/// The bytes held across every state of every Buffer while the open
/// texts are no larger together than one file may be: that is where most
/// undo has room. Past it every byte open brings [`TEXTS`] more. This is
/// also the most the open texts may have together when one is opened or
/// read again, so at most 1 GiB is held. Beside it a change has the text
/// it is making, and a save the one it writes.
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

/// Whether `source` can be read now.
fn readable(ctx: &dyn Calls, source: Rd) -> Result<(), Error> {
    let h = ctx.open(source, Rights::READ)?;
    let read = ops::read(ctx, h, 0, 1);
    ops::close(ctx, h)?;
    read.map(|_| ())
}

/// What one text gives when it goes.
enum Given {
    /// These bytes: it can be read again. None for one still in use.
    Room(usize),
    /// These bytes, but its file has another text now.
    Changed(usize),
    /// Nothing: its file cannot be read, or was saved here and changed
    /// after that. It may be the last copy. These bytes, once a person has
    /// opened it again: none where the file is past what opens as a text.
    Last(usize),
}

/// The texts that do not go in their turn.
#[derive(Default)]
struct Short {
    /// Those that are [`Given::Changed`], and what they give.
    changed: VecDeque<(Rd, usize)>,
    /// Those that are [`Given::Last`], and what they would give.
    stays: Vec<(Rd, usize)>,
}

impl Short {
    /// The largest that stays, where all of them make up the `missing`
    /// bytes. Else none of them is what helps.
    fn named(&self, missing: usize) -> Option<Rd> {
        let held: usize = self.stays.iter().map(|(_, bytes)| bytes).sum();
        let first = self.stays.iter().rev().max_by_key(|(_, bytes)| bytes);
        first.filter(|_| held >= missing).map(|(rd, _)| *rd)
    }
}

impl leaving::Api for Text {
    fn leaving(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        ask: leaving::Ask,
    ) -> Result<leaving::Left, Error> {
        let len = resident::length(ctx, ask.source)?;
        if len > EAGER_BYTES {
            return Err(Error::NoSpace);
        }
        let len = usize::try_from(len).map_err(|_| Error::NoSpace)?;
        let state = self.state.borrow();
        let opened = state.opened.clone();
        // One that another holds too would stay when the caller closes it.
        // A Client may have a second handle, bound to its link.
        let bound = |rd: &Rd| {
            state.openings.values().filter(|o| o.buffer == *rd).count()
        };
        let alone =
            |rd: &Rd| state.holders.get(rd).is_none_or(|n| *n <= 1 + bound(rd));
        let held = ask.held.iter().filter_map(|rd| opened.get(rd).copied());
        let held: Vec<Rd> = held.filter(alone).collect();
        drop(state);
        let own = opened.get(&ask.source).copied();
        let (going, stays) = match self.enough(ctx, len, own, &held) {
            Ok(going) => (going, None),
            Err(named) => (Vec::new(), named),
        };
        let mut leaving = ask.held;
        leaving.retain(|rd| {
            opened.get(rd).is_some_and(|buffer| going.contains(buffer))
        });
        let named = opened.iter().find(|(_, buffer)| Some(**buffer) == stays);
        let stays = named.map_or(Rd::NONE, |(source, _)| *source);
        Ok(leaving::Left { going: leaving, stays })
    }
}

impl Text {
    /// Room among the open texts for one of `len` bytes, in place of the
    /// one `instead` has. Where they would pass the limit, closed ones
    /// go, the one closed first before the others. `NoSpace`, with
    /// nothing gone, when all of them are too few.
    pub(crate) fn admitted(
        &self,
        ctx: &dyn Calls,
        len: usize,
        instead: Option<Rd>,
    ) -> Result<(), Error> {
        let going = self.enough(ctx, len, instead, &[]);
        let going = going.map_err(|_| Error::NoSpace)?;
        going.into_iter().try_for_each(|rd| self.let_go(ctx, rd))
    }

    /// The closed texts that go when `buffer` gets the `len` bytes of its
    /// file, which take `need` more. `NoSpace` where that is no room, also
    /// with all undo that may go. Nothing goes yet: the load can fail.
    pub(crate) fn loadable(
        &self,
        ctx: &dyn Calls,
        len: usize,
        need: usize,
        buffer: Rd,
    ) -> Result<Vec<Rd>, Error> {
        let closed = self.enough(ctx, len, Some(buffer), &[]);
        let closed = closed.map_err(|_| Error::NoSpace)?;
        self.going(need, Some(buffer), &closed)?;
        Ok(closed)
    }

    /// The texts that go for one of `len` bytes in place of `instead`:
    /// as many as it takes of the closed ones, and then of `held`. Those
    /// whose file has another text now go after all the others. Where all
    /// are too few, the one that stays and would help most.
    fn enough(
        &self,
        ctx: &dyn Calls,
        len: usize,
        instead: Option<Rd>,
        held: &[Rd],
    ) -> Result<Vec<Rd>, Option<Rd>> {
        let state = self.state.borrow();
        let others = state.nodes.iter().filter(|(rd, _)| Some(**rd) != instead);
        let open: usize = others.map(|(_, node)| size(node)).sum();
        let mut closed = state.closed.clone();
        drop(state);
        let mut over = (open + len).saturating_sub(self.limit);
        closed.extend_from_slice(held);
        let mut seen = BTreeSet::from_iter(instead);
        closed.retain(|rd| seen.insert(*rd));
        let mut closed = closed.into_iter();
        let mut going = Vec::new();
        let mut short = Short::default();
        let mut next = || {
            let in_turn = |rd| self.in_turn(ctx, rd, &mut short);
            closed.find_map(in_turn).or_else(|| short.changed.pop_front())
        };
        while over != 0
            && let Some((rd, bytes)) = next()
        {
            going.extend((bytes != 0).then_some(rd));
            over = over.saturating_sub(bytes);
        }
        if over == 0 { Ok(going) } else { Err(short.named(over)) }
    }

    /// `buffer` and what it gives, or none where its turn is not now.
    fn in_turn(
        &self,
        ctx: &dyn Calls,
        buffer: Rd,
        short: &mut Short,
    ) -> Option<(Rd, usize)> {
        match self.given(ctx, buffer) {
            Given::Room(bytes) => return Some((buffer, bytes)),
            Given::Changed(bytes) => short.changed.push_back((buffer, bytes)),
            Given::Last(bytes) => short.stays.push((buffer, bytes)),
        }
        None
    }

    /// What `buffer` gives when it goes. A file with another time or
    /// name than when it was read or saved is read to see if it changed.
    fn given(&self, ctx: &dyn Calls, buffer: Rd) -> Given {
        let bytes = match self.rereadable(ctx, buffer) {
            Ok(bytes) => bytes,
            Err(held) => return Given::Last(held),
        };
        let file = self.admission(ctx, buffer);
        let same = file.is_ok_and(|file| file.is_none_or(|f| !f.changed));
        if bytes == 0 || same || self.unchanged(ctx, buffer) {
            return Given::Room(bytes);
        }
        let state = self.state.borrow();
        let Some(Node::Buffer { source: Some(source), history }) =
            state.nodes.get(&buffer)
        else {
            return Given::Changed(bytes);
        };
        if !history.ours {
            return Given::Changed(bytes);
        }
        let source = *source;
        drop(state);
        let len = resident::length(ctx, source);
        let grown = len.is_ok_and(|len| len > EAGER_BYTES);
        Given::Last(if grown { 0 } else { bytes })
    }

    /// Whether the file of `buffer` has the bytes held.
    fn unchanged(&self, ctx: &dyn Calls, buffer: Rd) -> bool {
        let state = self.state.borrow();
        let Some(Node::Buffer { source: Some(source), history }) =
            state.nodes.get(&buffer)
        else {
            return false;
        };
        let source = *source;
        let length = history.published_bytes().map(|held| held.len() as u64);
        drop(state);
        if length.is_err() || resident::length(ctx, source) != length {
            return false;
        }
        let Ok(bytes) = crate::fetch(ctx, source) else { return false };
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&buffer)
        else {
            return false;
        };
        history.published_bytes() == Ok(&bytes)
    }

    /// The bytes `buffer` takes, where they can be read from its file:
    /// 0 for a text with unsaved edits, one a job still works on and one
    /// over nothing. An error with them for one whose file is gone or
    /// cannot be read.
    fn rereadable(&self, ctx: &dyn Calls, buffer: Rd) -> Result<usize, usize> {
        let state = self.state.borrow();
        let Some(node) = state.nodes.get(&buffer) else { return Ok(0) };
        let Node::Buffer { source: Some(source), history } = node else {
            return Ok(0);
        };
        let bytes = size(node);
        let source = *source;
        let saved = history.head() == history.published_revision();
        drop(state);
        let saving = self.saves.borrow().values().any(|s| s.buffer == buffer);
        let refreshes = self.refreshes.borrow();
        let busy = saving || refreshes.values().any(|r| r.buffer == buffer);
        if !saved || busy {
            return Ok(0);
        }
        readable(ctx, source).map(|()| bytes).map_err(|_| bytes)
    }

    /// The closed `buffer` forgotten with its undo. Its file opens as a
    /// new Buffer.
    pub(crate) fn let_go(
        &self,
        ctx: &dyn Calls,
        buffer: Rd,
    ) -> Result<(), Error> {
        let below = ops::children(ctx, buffer)?;
        ctx.unregister(buffer)?;
        let mut state = self.state.borrow_mut();
        for rd in below {
            state.nodes.remove(&rd);
        }
        state.closed.retain(|rd| *rd != buffer);
        state.versions.remove(&buffer);
        state.opened.retain(|_, rd| *rd != buffer);
        if let Some(Node::Buffer { history, .. }) = state.nodes.remove(&buffer)
        {
            state.held -= history.charge();
        }
        Ok(())
    }

    /// `known`, the closed Buffer of `source`, or none where it is let
    /// go: a text past [`LARGEST`] could not be read again in place, so
    /// it would stay as it is when its file changes. So does one whose
    /// file grew past it; that one stays when it may be the last copy.
    pub(crate) fn reopened(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        known: Rd,
    ) -> Result<Option<Rd>, Error> {
        let grown = self.state.borrow().nodes.get(&known).map_or(0, size);
        let goes = if grown > LARGEST {
            self.rereadable(ctx, known).is_ok_and(|bytes| bytes != 0)
        } else {
            resident::length(ctx, source).is_ok_and(|len| len > EAGER_BYTES)
                && matches!(self.given(ctx, known), Given::Changed(1..))
        };
        if goes {
            self.let_go(ctx, known)?;
            return Ok(None);
        }
        let mut state = self.state.borrow_mut();
        // Whoever asked opens it next: it is the last to go until then.
        if state.closed.contains(&known) {
            state.closed.retain(|rd| *rd != known);
            state.closed.push(known);
        }
        Ok(Some(known))
    }

    /// The bytes that may still be held.
    pub(crate) fn left(&self) -> usize {
        self.left_without(&[])
    }

    /// The bytes that may still be held once the `closed` texts are gone.
    fn left_without(&self, closed: &[Rd]) -> usize {
        let state = self.state.borrow();
        let stay = state.nodes.iter().filter(|(rd, _)| !closed.contains(rd));
        let open: usize = stay.map(|(_, node)| size(node)).sum();
        let given = closed.iter().map(|rd| match state.nodes.get(rd) {
            Some(Node::Buffer { history, .. }) => history.charge(),
            _ => 0,
        });
        let held = state.held - given.sum::<usize>();
        let more = open.min(self.limit).saturating_sub(LARGEST);
        (self.limit + TEXTS * more).saturating_sub(held)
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
        let going = self.going(need, own, &[])?;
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

    /// The states that go for `need` more bytes, once the `closed` texts
    /// are gone.
    fn going(
        &self,
        need: usize,
        own: Option<Rd>,
        closed: &[Rd],
    ) -> Result<Vec<(Rd, u64)>, Error> {
        let mut short = need.saturating_sub(self.left_without(closed));
        let mut going = Vec::new();
        if short == 0 {
            return Ok(going);
        }
        let mut undo = self.undo(own);
        undo.retain(|undo| !closed.contains(&undo.buffer));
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
