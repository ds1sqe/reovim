//! Prepare ranges and byte patches before the single History installation.

use alloc::string::String;
use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, Error, Flags, Kind, Rd};
use reovim_sdk::ops;

use crate::{BUFFER, Node, Text, bytes, fits, resident, states::History};

impl Text {
    pub(crate) fn byte_buffer(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        source: Rd,
        input: resident::Input,
    ) -> Result<Rd, Error> {
        let held = input.held;
        let result = self.install_bytes(ctx, home, source, input);
        result.inspect_err(|_| {
            let _ = ops::close(ctx, held);
        })
    }

    fn install_bytes(
        &self,
        ctx: &dyn Calls,
        home: Rd,
        source: Rd,
        input: resident::Input,
    ) -> Result<Rd, Error> {
        let history = History::lazy(input.length);
        let took = History::byte_cost(&Vec::new())
            + crate::pieces::initial_cost()
            + resident::Input::budget();
        fits(took, self.limit - self.state.borrow().held)?;
        let node = Node::Buffer { source: Some(source), history };
        let name = alloc::format!("{}", source.0);
        let apis = &self.decls[2..];
        let rd = self.add(ctx, home, &name, BUFFER, apis, node)?;
        let pointer = self.add(
            ctx,
            rd,
            "source",
            Flags::READ,
            &[],
            Node::Pointer(source),
        );
        if let Err(error) = pointer {
            let _ = ctx.unregister(rd);
            self.state.borrow_mut().nodes.remove(&rd);
            return Err(error);
        }
        self.resident.borrow_mut().insert(rd, input);
        let mut state = self.state.borrow_mut();
        state.held += took;
        state.opened.insert(source, rd);
        Ok(rd)
    }

    pub(crate) fn validate_input(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let inputs = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        if let Some(input) = inputs.get(&rd) {
            input.validate(ctx)?;
        }
        Ok(())
    }

    pub(crate) fn byte_read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: Option<u64>,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let (head, pieces) = self.byte_state(rd, expected)?;
        if len > 65_536 {
            return Err(Error::NoSpace);
        }
        let (at, len) = requested(pieces.len(), expected.is_some(), at, len)?;
        let mut inputs =
            self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let input = inputs.get_mut(&rd).ok_or(Error::Gone)?;
        input.validate(ctx)?;
        let bytes = pieces.read(at, len, |at, len| input.read(ctx, at, len))?;
        input.validate(ctx)?;
        self.check_head(rd, head)?;
        Ok(bytes)
    }

    fn byte_state(
        &self,
        rd: Rd,
        expected: Option<u64>,
    ) -> Result<(u64, crate::pieces::Pieces), Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Unsupported);
        };
        if let Some(expected) = expected {
            super::revision(history.head(), expected)?;
        }
        let pieces = history.pieces().ok_or(Error::Unsupported)?.clone();
        Ok((history.head(), pieces))
    }

    fn byte_room(&self, rd: Rd) -> Result<(), Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Gone);
        };
        history.byte_room()
    }

    fn check_head(&self, rd: Rd, expected: u64) -> Result<(), Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&rd) else {
            return Err(Error::Gone);
        };
        super::revision(history.head(), expected)
    }

    pub(crate) fn byte_replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: bytes::Replace,
    ) -> Result<u64, Error> {
        let (head, before) = self.byte_state(rd, Some(request.expected))?;
        super::candidate_len(before.len(), &request.edits)?;
        self.byte_room(rd)?;
        let minimum = preflight(&request.edits)?;
        fits(minimum, self.limit - self.state.borrow().held)?;
        let (pieces, patches) =
            self.prepared_bytes(ctx, rd, &before, request)?;
        let took = History::byte_cost(&patches);
        let label = String::from("replace");
        let mut state = self.state.borrow_mut();
        fits(took, self.limit - state.held)?;
        let Some(Node::Buffer { history, .. }) = state.nodes.get_mut(&rd)
        else {
            return Err(Error::Gone);
        };
        super::revision(history.head(), head)?;
        history.reserve_byte_state(pieces.slots(), patches.len())?;
        history.commit_bytes(label, pieces, patches);
        let head = history.head();
        state.held += took;
        drop(state);
        ctx.changed(rd, Kind::Modify)?;
        Ok(head)
    }

    fn prepared_bytes(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        before: &crate::pieces::Pieces,
        request: bytes::Replace,
    ) -> Result<(crate::pieces::Pieces, Vec<crate::pieces::Patch>), Error> {
        let mut inputs =
            self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let input = inputs.get_mut(&rd).ok_or(Error::Gone)?;
        input.validate(ctx)?;
        let next = before
            .replaced(request.edits, |at, len| input.read(ctx, at, len))?;
        input.validate(ctx)?;
        Ok(next)
    }
}

fn requested(
    length: u64,
    guarded: bool,
    at: u64,
    len: usize,
) -> Result<(u64, usize), Error> {
    if guarded {
        let end = at.checked_add(len as u64).ok_or(Error::Invalid)?;
        if end > length {
            return Err(Error::Invalid);
        }
        return Ok((at, len));
    }
    let at = at.min(length);
    let len = usize::try_from((length - at).min(len as u64))
        .map_err(|_| Error::Invalid)?;
    Ok((at, len))
}

fn preflight(edits: &[bytes::Edit]) -> Result<usize, Error> {
    let mut total = History::byte_cost(&Vec::new());
    for edit in edits {
        let removed = usize::try_from(edit.len).map_err(|_| Error::NoSpace)?;
        total = total
            .checked_add(removed)
            .and_then(|n| n.checked_add(edit.bytes.capacity()))
            .ok_or(Error::NoSpace)?;
    }
    Ok(total)
}
