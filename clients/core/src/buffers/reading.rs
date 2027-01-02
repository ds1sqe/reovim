//! A text and the head of its history, read as the pair they are.
//!
//! An edit is made in the text shown and sent with the head of the draft.
//! A text of one revision under the head of another would have the Server
//! take that edit at a wrong place.

use alloc::vec::Vec;
use reovim_kernel_interface::{Calls, Error, Handle, Op, Out, Reply};
use reovim_sdk::{decode, encode, ops};
use reovim_text_api::{bytes, history};

use super::Conflict;
use super::paging::{Paging, presentation};

/// How often a read is started again as another Client edited meanwhile.
pub(super) const TRIES: usize = 8;
/// How much text those starts may cost together: 64 requests, which is
/// eight seconds over a link that takes 60 ms each way. A person who gets
/// a text of several revisions instead gives up what is typed in it.
pub(super) const SPOILT: usize = 4 << 20;
/// The most that one request reads, and that no edit can come between.
pub(super) const PIECE: u32 = 65_536;

/// How many of them one wait brings, half of what may be spoilt.
const TOGETHER: usize = 32;

/// What a draft reads from, and what the Buffer there offers.
#[derive(Clone, Copy)]
pub struct Source {
    pub h: Handle,
    /// Whether only the size of its bytes is shown.
    pub sized: bool,
    pub versioned: bool,
    /// Whether a read can name the revision it wants.
    pub raw: bool,
}

pub struct Taken {
    pub bytes: Vec<u8>,
    pub paging: Option<Paging>,
    pub tree: Option<history::Tree>,
    /// The text may not be that of the head: no edit goes down from it.
    pub behind: Option<Conflict>,
}

impl Source {
    /// The text and its history. `page` reads the page to show, if any.
    /// Another Client who never rests leaves a text that is behind. It is
    /// shown all the same: the next event of the Buffer or a reload brings
    /// a newer one.
    pub fn taken(
        self,
        ctx: &dyn Calls,
        page: impl Fn() -> Result<Option<Paging>, Error>,
    ) -> Result<Taken, Error> {
        let (mut tries, mut spoilt) = (0, 0);
        let mut taken = Err(Error::Stale);
        while tries < TRIES && matches!(taken, Err(Error::Stale)) {
            taken = self.once(ctx, &page, &mut spoilt);
            tries += 1;
        }
        if !matches!(taken, Err(Error::Stale)) {
            return taken;
        }
        let (tree, paging) = (self.tree(ctx)?, page()?);
        let bytes = self.loose(ctx, paging.as_ref())?;
        let behind = tree.is_some().then(|| conflict(&bytes));
        Ok(Taken { bytes, paging, tree, behind })
    }

    fn once(
        self,
        ctx: &dyn Calls,
        page: &impl Fn() -> Result<Option<Paging>, Error>,
        spoilt: &mut usize,
    ) -> Result<Taken, Error> {
        let (tree, shape) = self.head(ctx)?;
        let paging = page()?;
        let (bytes, behind) = match (&tree, shape) {
            (Some(tree), Some(shape)) if paging.is_none() => {
                self.pieces(ctx, tree.head, &shape, spoilt)?
            }
            _ => {
                let head = tree.as_ref().map(|tree| tree.head);
                (self.read(ctx, paging.as_ref(), head)?, None)
            }
        };
        Ok(Taken { bytes, paging, tree, behind })
    }

    const fn plain(self, page: Option<&Paging>) -> bool {
        self.raw && !self.sized && page.is_none()
    }

    fn tree(self, mut ctx: &dyn Calls) -> Result<Option<history::Tree>, Error> {
        self.versioned
            .then(|| history::Call(&mut ctx, self.h).tree())
            .transpose()
    }

    /// The history, and the length where the text is read in pieces.
    fn head(
        self,
        ctx: &dyn Calls,
    ) -> Result<(Option<history::Tree>, Option<bytes::Snapshot>), Error> {
        if !self.versioned || !self.plain(None) {
            return Ok((self.tree(ctx)?, None));
        }
        let ask =
            |api| Op::Call { h: self.h, api, method: 0, input: Vec::new() };
        let asks = alloc::vec![ask(history::hash()), ask(bytes::hash())];
        let mut replies = ctx.together(asks).into_iter().map(output);
        let mut next = || replies.next().ok_or(Error::Invalid)?;
        Ok((Some(decode(&next()?)?), Some(decode(&next()?)?)))
    }

    /// The text at `head`, or `Stale` where the Buffer went on.
    fn read(
        self,
        mut ctx: &dyn Calls,
        page: Option<&Paging>,
        head: Option<u64>,
    ) -> Result<Vec<u8>, Error> {
        let bytes = presentation(ctx, self.h, self.sized, page)?;
        if let Some(head) = head
            && history::Call(&mut ctx, self.h).current()?.head != head
        {
            return Err(Error::Stale);
        }
        Ok(bytes)
    }

    /// The Server refuses each piece that is not of the revision `head`.
    fn pieces(
        self,
        ctx: &dyn Calls,
        head: u64,
        shape: &bytes::Snapshot,
        spoilt: &mut usize,
    ) -> Result<(Vec<u8>, Option<Conflict>), Error> {
        if shape.revision != head {
            return Err(Error::Stale);
        }
        let mut text = Vec::new();
        let read = self.filled(ctx, shape, &mut text, spoilt);
        if read != Err(Error::Stale) {
            return read.map(|()| (text, None));
        }
        if *spoilt <= SPOILT {
            return Err(Error::Stale);
        }
        // To start again would take too long: the rest is read as it is
        // now.
        rest(ctx, self.h, &mut text)?;
        Ok((text, Some(Conflict::Torn)))
    }

    /// The pieces need nothing of each other, so the first try asks for
    /// many at once. Beside a peer who edits that is in vain, and the next
    /// tries stop at the first piece refused.
    fn filled(
        self,
        ctx: &dyn Calls,
        shape: &bytes::Snapshot,
        text: &mut Vec<u8>,
        spoilt: &mut usize,
    ) -> Result<(), Error> {
        let most = if *spoilt == 0 { TOGETHER } else { 1 };
        while (text.len() as u64) < shape.length {
            let (from, pieces) = (text.len(), self.asks(shape, text.len()));
            let asks: Vec<_> = pieces.take(most).collect();
            let asked = asks.len() * PIECE as usize;
            append(ctx, asks, text).inspect_err(|_| *spoilt += from + asked)?;
        }
        Ok(())
    }

    fn asks(
        self,
        shape: &bytes::Snapshot,
        from: usize,
    ) -> impl Iterator<Item = Op> {
        let length = usize::try_from(shape.length).unwrap_or(usize::MAX);
        (from..length).step_by(PIECE as usize).map(move |at| Op::Call {
            h: self.h,
            api: bytes::hash(),
            method: 1,
            input: encode(&piece(shape, at)),
        })
    }

    /// The text as it comes, of no revision in particular. A page is still
    /// refused: whoever shows it reads more of the same revision.
    fn loose(
        self,
        ctx: &dyn Calls,
        page: Option<&Paging>,
    ) -> Result<Vec<u8>, Error> {
        if !self.plain(page) {
            return presentation(ctx, self.h, self.sized, page);
        }
        let mut text = Vec::new();
        rest(ctx, self.h, &mut text)?;
        Ok(text)
    }
}

/// What a call answered.
fn output(reply: Reply<Out>) -> Result<Vec<u8>, Error> {
    match ops::ready(reply)? {
        Out::Bytes(bytes) => Ok(bytes),
        _ => Err(Error::Invalid),
    }
}

/// The pieces that `asks` are answered with, behind `text`.
fn append(
    ctx: &dyn Calls,
    asks: Vec<Op>,
    text: &mut Vec<u8>,
) -> Result<(), Error> {
    for reply in ctx.together(asks) {
        let piece: Vec<u8> = decode(&output(reply)?)?;
        (!piece.is_empty()).then_some(()).ok_or(Error::Invalid)?;
        text.extend(piece);
    }
    Ok(())
}

/// What follows `text`. A short piece is the last: to wait for an empty
/// one would never end beside a text that grows at each request.
pub(super) fn rest(
    ctx: &dyn Calls,
    h: Handle,
    text: &mut Vec<u8>,
) -> Result<(), Error> {
    let mut last = false;
    while !last {
        let piece = ops::read(ctx, h, text.len() as u64, PIECE)?;
        last = piece.len() < PIECE as usize;
        text.extend(piece);
    }
    Ok(())
}

/// The request for what follows the first `read` bytes. It names the
/// revision, whose text never changes: the pieces belong together, whatever
/// another Client did between them.
pub(super) fn piece(shape: &bytes::Snapshot, read: usize) -> bytes::Read {
    let at = read as u64;
    let left = u32::try_from(shape.length.saturating_sub(at));
    let len = left.unwrap_or(PIECE).min(PIECE);
    bytes::Read { expected: shape.revision, at, len }
}

/// One request reads a text as it was at one time, more of them may not.
const fn conflict(bytes: &[u8]) -> Conflict {
    if bytes.len() < PIECE as usize { Conflict::Behind } else { Conflict::Torn }
}
