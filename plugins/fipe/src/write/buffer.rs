//! An append to a Buffer, beside whoever edits it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_sdk::ops;
use reovim_text_api::{bytes, seen, text};

/// How often an insert is tried while others keep changing the text.
const TRIES: u32 = 64;

/// The most bytes that `bytes.replace` takes in one call.
const PIECE: usize = 65_536;

/// The most bytes of one edit of `seen.replace_many`.
const EDIT: usize = 1 << 20;

/// The most edits of one call, of either api.
const EDITS: usize = 256;

const CROWDED: &str = "the text changed at every try";

/// A target whose text takes an insert only at the revision it was read.
pub struct Buffer {
    rd: Rd,
    /// Whether it takes longer text in one call, which is one undo.
    text: bool,
}

impl Buffer {
    /// The Buffer at `rd`, or none where something else is.
    pub fn at(ctx: &dyn Calls, rd: Rd) -> Result<Option<Self>, Error> {
        let apis = ops::info(ctx, rd)?.apis;
        let text =
            [text::hash(), seen::hash()].iter().all(|api| apis.contains(api));
        Ok(apis.contains(&bytes::hash()).then_some(Self { rd, text }))
    }

    /// Puts `added` behind the text and nothing else, so an undo takes back
    /// nothing else. The words say how much got in when somebody changed the
    /// text at every try, or when an error came after a part of it. They
    /// count the bytes `before`, earlier pieces of the same stream, too.
    pub fn append(
        &self,
        ctx: &dyn Calls,
        added: &[u8],
        before: usize,
    ) -> Result<Option<String>, Error> {
        let h = ctx.open(self.rd, Rights::READ.union(Rights::WRITE))?;
        let done = insert(ctx, h, self.text, added, before);
        let closed = ops::close(ctx, h);
        let done = done?;
        closed.map(|()| done)
    }
}

fn insert(
    ctx: &dyn Calls,
    h: Handle,
    text: bool,
    added: &[u8],
    before: usize,
) -> Result<Option<String>, Error> {
    let all = before + added.len();
    if text
        && added.len() > PIECE
        && let Ok(added) = core::str::from_utf8(added)
        && let Some(pieces) = pieces(added)
    {
        let done = at_end(ctx, h, |ctx, end| many(ctx, h, end, &pieces))?;
        return Ok((!done).then(|| refusal(CROWDED, before, all)));
    }
    let mut done = before;
    for piece in added.chunks(PIECE) {
        match at_end(ctx, h, |ctx, end| one(ctx, h, end, piece)) {
            Ok(true) => done += piece.len(),
            Ok(false) => return Ok(Some(refusal(CROWDED, done, all))),
            Err(error) if done == 0 => return Err(error),
            Err(error) => {
                return Ok(Some(refusal(&format!("{error:?}"), done, all)));
            }
        }
    }
    Ok(None)
}

/// The words for an append of which only `added` of `all` bytes got in.
pub fn refusal(why: &str, added: usize, all: usize) -> String {
    format!("{why}: {added} of {all} bytes were appended")
}

/// Runs `insert` for the end that the text has now, and again when the text
/// changed before it came. False when it changed each time.
fn at_end(
    mut ctx: &dyn Calls,
    h: Handle,
    insert: impl Fn(&dyn Calls, &bytes::Snapshot) -> Result<u64, Error>,
) -> Result<bool, Error> {
    for _ in 0..TRIES {
        let end = bytes::Call(&mut ctx, h).snapshot();
        match end.and_then(|end| insert(ctx, &end)) {
            Err(Error::Stale) => {}
            done => return done.map(|_| true),
        }
    }
    Ok(false)
}

fn one(
    mut ctx: &dyn Calls,
    h: Handle,
    end: &bytes::Snapshot,
    piece: &[u8],
) -> Result<u64, Error> {
    let edit = bytes::Edit { at: end.length, len: 0, bytes: piece.to_vec() };
    bytes::Call(&mut ctx, h).replace(bytes::Replace {
        expected: end.revision,
        edits: [edit].into(),
    })
}

fn many(
    mut ctx: &dyn Calls,
    h: Handle,
    end: &bytes::Snapshot,
    pieces: &[&str],
) -> Result<u64, Error> {
    let mut at = end.length;
    let edits = pieces.iter().map(|piece| {
        let edit = text::Edit { at, len: 0, text: String::from(*piece) };
        at += piece.len() as u64;
        edit
    });
    let edits = edits.collect();
    seen::Call(&mut ctx, h)
        .replace_many(text::Many { expected: end.revision, edits })
}

/// `text` cut between letters for one call, or none where it is too long.
fn pieces(mut text: &str) -> Option<Vec<&str>> {
    let mut pieces = Vec::new();
    while !text.is_empty() {
        let (piece, rest) = text.split_at(text.floor_char_boundary(EDIT));
        pieces.push(piece);
        text = rest;
    }
    (pieces.len() <= EDITS).then_some(pieces)
}
