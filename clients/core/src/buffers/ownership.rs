//! Disposable scratch drafts retained by a Plugin's normal handles.

use super::{
    Buffers, Calls, Error, Flags, Handle, Kind, NONE, Node, Rd, State, ops,
};

impl Buffers {
    pub(super) fn attach_identity(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        over: Rd,
        source: Option<Rd>,
        flags: Flags,
    ) -> Result<(), Error> {
        self.add(ctx, rd, "over", Flags::READ, &[], Node::Pointer(over))?;
        let local_source = source == Some(over)
            && !flags.contains(Flags::WRITE)
            && self
                .host
                .upgrade()
                .and_then(|host| host.serving_module(over))
                .is_some();
        if source.is_none() || local_source {
            self.add(
                ctx,
                rd,
                "owner",
                Flags::READ.union(Flags::WRITE),
                &[],
                Node::Owner { draft: rd, owner: NONE, lease: None },
            )?;
        }
        if let Some(source) = source {
            self.add(
                ctx,
                rd,
                "source",
                Flags::READ,
                &[],
                Node::Pointer(source),
            )?;
        }
        Ok(())
    }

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
        let (owner, draft) = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Owner { owner, draft, .. }) => (*owner, *draft),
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
        let module = host.serving_module(owner).ok_or(Error::Invalid)?;
        if let Some(source) = self.on(draft, |draft| draft.source)?
            && host.serving_module(source) != Some(module)
        {
            return Err(Error::Denied);
        }
        self.state.borrow_mut().retaining = Some(rd);
        let held = host.hold(owner, rd);
        self.state.borrow_mut().retaining = None;
        let held = held?;
        let mut s = self.state.borrow_mut();
        let cookie = s.next_lease;
        let Some(Node::Owner { owner: target, lease, .. }) =
            s.nodes.get_mut(&rd)
        else {
            return Err(Error::Gone);
        };
        *target = owner;
        *lease = Some((cookie, held));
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

pub(super) fn remove_children(
    state: &mut State,
    children: &[Rd],
) -> Option<Handle> {
    let mut lease = None;
    for rd in children {
        if let Some(Node::Owner { lease: held, .. }) = state.nodes.remove(rd) {
            lease = held;
        }
    }
    // On owner unload this lease's close is already on the stack.
    let (cookie, h) = lease?;
    state.leases.remove(&cookie).map(|_| h)
}
