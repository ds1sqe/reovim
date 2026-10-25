//! Revision-guarded raw bytes share the Buffer's one History.

use alloc::vec::Vec;
use core::ops::Range;

use reovim_kernel_interface::{Calls, Error, Rd};

use crate::{Node, Text, bytes, stored};

const fn revision(head: u64, expected: u64) -> Result<(), Error> {
    if expected == 0 {
        return Err(Error::Invalid);
    }
    if head != expected {
        return Err(Error::Stale);
    }
    Ok(())
}

fn range(at: u64, len: u64, length: usize) -> Result<Range<usize>, Error> {
    let end = at.checked_add(len).ok_or(Error::Invalid)?;
    if end > length as u64 {
        return Err(Error::Invalid);
    }
    let start = usize::try_from(at).map_err(|_| Error::Invalid)?;
    let end = usize::try_from(end).map_err(|_| Error::Invalid)?;
    Ok(start..end)
}

/// Check evolving ranges and the aggregate budget before copying a state.
fn candidate_len(length: usize, edits: &[bytes::Edit]) -> Result<usize, Error> {
    if edits.len() > 256 {
        return Err(Error::NoSpace);
    }
    let (mut length, mut removed, mut inserted) = (length, 0_u64, 0_u64);
    for edit in edits {
        let cut = range(edit.at, edit.len, length)?;
        removed = removed.checked_add(edit.len).ok_or(Error::NoSpace)?;
        inserted = inserted
            .checked_add(edit.bytes.len() as u64)
            .ok_or(Error::NoSpace)?;
        if removed > 65_536 || inserted > 65_536 {
            return Err(Error::NoSpace);
        }
        length = (length - cut.len())
            .checked_add(edit.bytes.len())
            .ok_or(Error::NoSpace)?;
    }
    Ok(length)
}

fn replaced(
    history: &mut crate::states::History,
    room: usize,
    request: bytes::Replace,
) -> Result<(u64, usize), Error> {
    revision(history.head(), request.expected)?;
    let length = candidate_len(history.draft().len(), &request.edits)?;
    crate::fits(length, room)?;
    let mut next = history.draft().to_vec();
    for edit in request.edits {
        let cut = range(edit.at, edit.len, next.len())?;
        next.splice(cut, edit.bytes);
    }
    let took = stored(history, room, "replace", next)?;
    Ok((history.head(), took))
}

impl bytes::Api for Text {
    fn snapshot(
        &self,
        _: &dyn Calls,
        rd: Rd,
    ) -> Result<bytes::Snapshot, Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Unsupported);
        };
        Ok(bytes::Snapshot {
            revision: history.head(),
            length: history.draft().len() as u64,
        })
    }

    fn read(
        &self,
        _: &dyn Calls,
        rd: Rd,
        request: bytes::Read,
    ) -> Result<Vec<u8>, Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Unsupported);
        };
        revision(history.head(), request.expected)?;
        if request.len > 65_536 {
            return Err(Error::NoSpace);
        }
        let draft = history.draft();
        let cut = range(request.at, u64::from(request.len), draft.len())?;
        Ok(draft[cut].to_vec())
    }

    fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: bytes::Replace,
    ) -> Result<u64, Error> {
        self.change(ctx, rd, |history, room| replaced(history, room, request))
    }
}
