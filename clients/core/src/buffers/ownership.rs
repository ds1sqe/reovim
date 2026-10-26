//! Disposable scratch drafts retained by a Plugin's normal handles.

use super::{Buffers, Calls, Error, Kind, NONE, Node, Rd, ops};

impl Buffers {
    pub(super) fn opened(&self, rd: Rd) -> Result<u64, Error> {
        let mut s = self.state.borrow_mut();
        if let Some(Node::Refresh(job)) = s.nodes.get_mut(&rd) {
            job.readers += 1;
            return Ok(rd.0);
        }
        if s.retaining != Some(rd) {
            return Ok(rd.0);
        }
        let draft = match s.nodes.get(&rd) {
            Some(Node::Owner { draft, .. }) => *draft,
            _ => return Err(Error::Invalid),
        };
        let cookie = s.next_lease.checked_add(1).ok_or(Error::NoSpace)?;
        s.next_lease = cookie;
        s.leases.insert(cookie, draft);
        Ok(cookie)
    }

    pub(super) fn claim(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let owner = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Owner { owner, .. }) => *owner,
            _ => return Err(Error::Invalid),
        };
        if owner != NONE {
            return Err(Error::Busy);
        }
        let owner: Rd = reovim_sdk::decode(bytes)?;
        if at != 0 || owner == NONE {
            return Err(Error::Invalid);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        self.state.borrow_mut().retaining = Some(rd);
        let held = host.hold(owner, rd);
        self.state.borrow_mut().retaining = None;
        held?;
        let mut s = self.state.borrow_mut();
        let Some(Node::Owner { owner: target, .. }) = s.nodes.get_mut(&rd)
        else {
            return Err(Error::Gone);
        };
        *target = owner;
        drop(s);
        ctx.changed(rd, Kind::Modify)?;
        Ok(bytes.len())
    }

    pub(super) fn disposable(&self, ctx: &dyn Calls, draft: Rd) -> bool {
        let Ok(rd) = ops::lookup(ctx, draft, "owner") else { return false };
        matches!(self.state.borrow().nodes.get(&rd),
            Some(Node::Owner { owner, .. }) if *owner != NONE)
    }

    pub(super) fn sourced(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let Ok(owner) = ops::lookup(ctx, draft, "owner") else { return Ok(()) };
        self.state.borrow_mut().nodes.remove(&owner);
        ctx.unregister(owner)
    }
}
