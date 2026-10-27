//! Resource ownership and cached-record reads; work runs only through pump.
use crate::{Mesh, Owned, Part, view::View};
use alloc::{format, vec::Vec};
use reovim_client_api::draft;
use reovim_kernel_interface::{
    Calls, Driver, DriverId, Error, Flags, Hash, Kind, Module, Rd, Reply,
    Rights,
};
use reovim_mesh_api::mesh_open;
use reovim_sdk::{encode, ops};

impl Module for Mesh {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let entry = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(entry, Flags::READ.union(Flags::WRITE), &self.decls[..1])?;
        let mut state = self.state.borrow_mut();
        state.home = Some(home);
        state.entry = Some(entry);
        Ok(())
    }
}

impl mesh_open::Api for Mesh {
    fn open(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        let info = ops::info(ctx, source)?;
        if !info.apis.contains(&draft::hash()) {
            return Err(Error::Unsupported);
        }
        if !info.flags.contains(Flags::READ) {
            return Err(Error::Denied);
        }
        self.registered(ctx, source)
    }

    fn pump(&self, ctx: &dyn Calls, _: Rd, view: Rd) -> Result<(), Error> {
        let leased = self
            .state
            .borrow()
            .roots
            .get(&view)
            .is_some_and(|root| root.readers != 0);
        if !leased {
            return Err(Error::Gone);
        }
        let result = self.with_view(ctx, view, |v| v.advance(ctx));
        if result == Err(Error::Gone) {
            self.retire(ctx, view)?;
        }
        result
    }
}

impl Mesh {
    fn registered(&self, ctx: &dyn Calls, source: Rd) -> Result<Rd, Error> {
        let mut state = self.state.borrow_mut();
        if state.roots.len() >= 64 {
            return Err(Error::NoSpace);
        }
        state.next = state.next.checked_add(1).ok_or(Error::NoSpace)?;
        let home = state.home.ok_or(Error::Gone)?;
        let name = format!("{}", state.next);
        drop(state);
        let rd = ctx.register(DriverId(0), home, Some(&name))?;
        let view = View::new(source);
        self.state.borrow_mut().roots.insert(
            rd,
            Owned {
                readers: 0,
                parsed: Rd(0),
                bytes: encode(&view.snapshot),
                view: Some(view),
            },
        );
        self.state.borrow_mut().nodes.insert(rd, (rd, Part::Root));
        self.children(ctx, rd).inspect_err(|_| {
            let _ = self.retire(ctx, rd);
        })?;
        Ok(rd)
    }

    fn children(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        ctx.report(root, Flags::READ.union(Flags::CONTAINER), &[])?;
        for (name, part) in [("source", Part::Source), ("parsed", Part::Parsed)]
        {
            self.child(ctx, root, name, part)?;
        }
        Ok(())
    }

    fn child(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        name: &str,
        part: Part,
    ) -> Result<(), Error> {
        let child = ctx.register(DriverId(0), root, Some(name))?;
        self.state.borrow_mut().nodes.insert(child, (root, part));
        let apis = match part {
            Part::Parsed => &self.decls[1..],
            _ => &[],
        };
        ctx.report(child, Flags::READ, apis)?;
        if matches!(part, Part::Parsed) {
            self.state
                .borrow_mut()
                .roots
                .get_mut(&root)
                .ok_or(Error::Gone)?
                .parsed = child;
        }
        Ok(())
    }

    fn with_view(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        run: impl FnOnce(&mut View) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut view = self
            .state
            .borrow_mut()
            .roots
            .get_mut(&root)
            .ok_or(Error::Gone)?
            .view
            .take()
            .ok_or(Error::Busy)?;
        let result = run(&mut view);
        if let Err(error) = result
            && error != Error::Gone
        {
            view.refused(error);
        }
        let bytes = view.dirty.then(|| encode(&view.snapshot));
        view.dirty = false;
        self.restored(ctx, root, view, bytes)?;
        result
    }

    fn restored(
        &self,
        ctx: &dyn Calls,
        root: Rd,
        mut view: View,
        bytes: Option<Vec<u8>>,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let Some(owned) = state.roots.get_mut(&root) else {
            drop(state);
            view.close(ctx);
            return Err(Error::Gone);
        };
        let changed = bytes.is_some();
        if let Some(bytes) = bytes {
            owned.bytes = bytes;
        }
        let parsed = owned.parsed;
        owned.view = Some(view);
        drop(state);
        if changed {
            ctx.changed(parsed, Kind::Modify)?;
            ctx.changed(root, Kind::Modify)?;
        }
        Ok(())
    }

    fn retire(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let owned = state.roots.remove(&root);
        state.nodes.retain(|_, (at, _)| *at != root);
        drop(state);
        if let Some(mut view) = owned.and_then(|o| o.view) {
            view.close(ctx);
        }
        ctx.unregister(root)
    }

    fn opened(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        rights: Rights,
    ) -> Result<u64, Error> {
        let mut state = self.state.borrow_mut();
        let node = state.nodes.get(&rd).copied();
        if node.is_none() && state.entry != Some(rd) {
            return Err(Error::Gone);
        }
        state.cookie = state.cookie.checked_add(1).ok_or(Error::NoSpace)?;
        let cookie = state.cookie;
        drop(state);
        let reader = self.acquire(ctx, node, rights)?;
        let mut state = self.state.borrow_mut();
        state.handles.insert(cookie, (rd, reader));
        Ok(cookie)
    }

    fn acquire(
        &self,
        ctx: &dyn Calls,
        node: Option<(Rd, Part)>,
        rights: Rights,
    ) -> Result<bool, Error> {
        let Some((root, part)) = node else { return Ok(false) };
        let readers =
            self.state.borrow().roots.get(&root).ok_or(Error::Gone)?.readers;
        let reader =
            matches!(part, Part::Root) && rights.contains(Rights::READ);
        if readers == 0 && !reader {
            return Err(Error::Gone);
        }
        if !reader {
            return Ok(false);
        }
        if readers == 0 {
            self.first_reader(ctx, root)?;
        }
        let mut state = self.state.borrow_mut();
        let owned = state.roots.get_mut(&root).ok_or(Error::Gone)?;
        owned.readers = owned.readers.checked_add(1).ok_or(Error::NoSpace)?;
        Ok(true)
    }

    fn first_reader(&self, ctx: &dyn Calls, root: Rd) -> Result<(), Error> {
        let result = self.with_view(ctx, root, |view| view.acquire(ctx));
        if result.is_err() {
            let _ = self.retire(ctx, root);
        }
        result
    }

    fn closed(&self, ctx: &dyn Calls, cookie: u64) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        let Some((rd, reader)) = state.handles.remove(&cookie) else {
            return Ok(());
        };
        if !reader {
            return Ok(());
        }
        let Some(owned) = state.roots.get_mut(&rd) else { return Ok(()) };
        owned.readers = owned.readers.saturating_sub(1);
        let retire = owned.readers == 0;
        drop(state);
        if retire {
            self.retire(ctx, rd)?;
        }
        Ok(())
    }

    fn reading(
        &self,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let state = self.state.borrow();
        let rd = state.handles.get(&cookie).ok_or(Error::Closed)?.0;
        let &(root, part) = state.nodes.get(&rd).ok_or(Error::Gone)?;
        let owned = state.roots.get(&root).ok_or(Error::Gone)?;
        if owned.readers == 0 {
            return Err(Error::Gone);
        }
        match part {
            Part::Root => Err(Error::Unsupported),
            Part::Source => {
                let view = owned.view.as_ref().ok_or(Error::Busy)?;
                Ok(reovim_kernel_interface::part(
                    &encode(&view.source),
                    at,
                    len,
                ))
            }
            Part::Parsed => record(&owned.bytes, at, len),
        }
    }
}

fn record(bytes: &[u8], at: u64, len: usize) -> Result<Vec<u8>, Error> {
    if at != 0 {
        return Ok(Vec::new());
    }
    if len < bytes.len() {
        return Err(Error::Invalid);
    }
    Ok(bytes.to_vec())
}

impl Driver for Mesh {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.opened(ctx, rd, rights).into()
    }

    fn read(
        &self,
        _: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.reading(h, at, len).into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.closed(ctx, h).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let state = self.state.borrow();
        let Some((rd, _)) = state.handles.get(&h).copied() else {
            return Reply::err(Error::Closed);
        };
        drop(state);
        if api != mesh_open::hash() {
            return Reply::err(Error::Unsupported);
        }
        mesh_open::dispatch(self, ctx, rd, method, input).into()
    }
}
