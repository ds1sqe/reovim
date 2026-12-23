//! Read-only directory sources for a composed editor.

use super::{Entry, container, creating, listing, parent_of, shown, spans};
use alloc::{collections::BTreeMap, format, rc::Rc, string::String, vec::Vec};
use core::cell::{Cell, RefCell};
use reovim_client_api::{NONE, directory, part, window};
use reovim_fs_api::members;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Kind, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::ops;

enum Revision {
    Events(u64),
    Directory(u64),
}

struct Snapshot {
    dir: Rd,
    handle: Handle,
    revision: Revision,
    entries: Vec<Entry>,
    text: String,
}

#[derive(Default)]
struct Provider {
    home: Cell<Option<Rd>>,
    /// The next listing's name. None is given twice, so that a path
    /// never comes to name another listing.
    next: Cell<u64>,
    snapshots: RefCell<BTreeMap<Rd, Snapshot>>,
}

/// Serve directory snapshots to the editor selected by the Client.
///
/// ```
/// let module = reovim_plugin_explorer::provider();
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn provider() -> Booted {
    let provider = Rc::new(Provider::default());
    Booted { module: provider.clone(), drivers: alloc::vec![provider] }
}

impl Module for Provider {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let service = ctx.register(DriverId(0), home, Some("list"))?;
        ctx.report(
            service,
            Flags::READ.union(Flags::WRITE),
            &[directory::decl()],
        )?;
        self.home.set(Some(home));
        Ok(())
    }
}

impl Driver for Provider {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        _: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.snapshots
            .borrow()
            .get(&Rd(h))
            .map(|s| part(s.text.as_bytes(), at, len))
            // The service itself, which is called and not read.
            .ok_or(Error::Unsupported)
            .into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        n: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != directory::hash() {
            return Reply::err(Error::Unsupported);
        }
        directory::dispatch(self, ctx, Rd(h), n, input).into()
    }
}

impl directory::Api for Provider {
    fn list(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        dir: Rd,
    ) -> Result<directory::Listing, Error> {
        let (snap, spans) = Snapshot::read(ctx, dir)?;
        let source = match self.register_source(ctx) {
            Ok(source) => source,
            Err(error) => {
                ops::close(ctx, snap.handle)?;
                return Err(error);
            }
        };
        let listed = snap.listed(source, spans);
        self.snapshots.borrow_mut().insert(source, snap);
        Ok(listed)
    }

    fn entry(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        row: directory::Row,
    ) -> Result<Rd, Error> {
        let snapshots = self.snapshots.borrow();
        let snap = snapshots.get(&row.source).ok_or(Error::Gone)?;
        let index = usize::try_from(row.row).map_err(|_| Error::Invalid)?;
        let Some(entry) = snap.entries.get(index) else { return Ok(NONE) };
        if entry.rd != NONE {
            return Ok(entry.rd);
        }
        match ops::lookup(ctx, snap.dir, &entry.name) {
            Err(Error::Gone) => Ok(NONE),
            found => found,
        }
    }

    fn position(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        find: directory::Find,
    ) -> Result<u64, Error> {
        let snapshots = self.snapshots.borrow();
        let snap = snapshots.get(&find.source).ok_or(Error::Gone)?;
        let fallback =
            find.fallback.min(snap.entries.len().saturating_sub(1) as u64);
        if find.entry == NONE {
            return Ok(fallback);
        }
        let name = if matches!(snap.revision, Revision::Directory(_))
            && ops::parent(ctx, find.entry)? == snap.dir
        {
            ops::info(ctx, find.entry)?.name
        } else {
            None
        };
        Ok(snap
            .entries
            .iter()
            .position(|entry| {
                entry.rd == find.entry
                    || entry.rd == NONE && name.as_ref() == Some(&entry.name)
            })
            .map_or(fallback, |row| row as u64))
    }

    fn parent(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        Ok(parent_of(ctx, self.directory(source)?)?.unwrap_or(NONE))
    }

    fn create(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        ask: directory::Create,
    ) -> Result<Rd, Error> {
        creating::create(ctx, self.directory(ask.source)?, &ask.name)
    }

    fn changed(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        source: Rd,
    ) -> Result<bool, Error> {
        let mut snapshots = self.snapshots.borrow_mut();
        let snap = snapshots.get_mut(&source).ok_or(Error::Gone)?;
        let cursor = match &mut snap.revision {
            Revision::Directory(version) => {
                let mut calls = ctx;
                let now = members::Call(&mut calls, snap.handle).version()?;
                return Ok(now != *version);
            }
            Revision::Events(cursor) => cursor,
        };
        let (events, next) = ops::since(ctx, *cursor)?;
        *cursor = next;
        let membership = events.iter().any(|e| {
            e.kind == Kind::Overflow
                || e.rd == snap.dir
                    && matches!(
                        e.kind,
                        Kind::Create | Kind::Delete | Kind::Move
                    )
        });
        Ok(membership && listing(ctx, snap.dir)? != snap.entries)
    }

    fn relist(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        ask: directory::Relist,
    ) -> Result<directory::Listing, Error> {
        self.directory(ask.source)?;
        let (snap, spans) = Snapshot::read(ctx, ask.directory)?;
        let listed = snap.listed(ask.source, spans);
        let old = self
            .snapshots
            .borrow_mut()
            .insert(ask.source, snap)
            .ok_or(Error::Gone)?;
        ops::close(ctx, old.handle)?;
        ctx.changed(ask.source, Kind::Modify)?;
        Ok(listed)
    }

    fn release(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<(), Error> {
        let snap =
            self.snapshots.borrow_mut().remove(&source).ok_or(Error::Gone)?;
        let closed = ops::close(ctx, snap.handle);
        let retired = ctx.unregister(source);
        closed.and(retired)
    }
}

impl Provider {
    fn register_source(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let home = self.home.get().ok_or(Error::Closed)?;
        let name = self.next.get();
        let rd = ctx.register(DriverId(0), home, Some(&format!("{name}")))?;
        self.next.set(name + 1);
        if let Err(error) = ctx.report(rd, Flags::READ, &[]) {
            ctx.unregister(rd)?;
            return Err(error);
        }
        Ok(rd)
    }

    fn directory(&self, rd: Rd) -> Result<Rd, Error> {
        self.snapshots.borrow().get(&rd).map(|s| s.dir).ok_or(Error::Gone)
    }
}

impl Snapshot {
    fn read(
        ctx: &dyn Calls,
        dir: Rd,
    ) -> Result<(Self, Vec<window::Span>), Error> {
        let native = container(ctx, dir)?.apis.contains(&members::hash());
        let handle = if native {
            ctx.open(dir, Rights::READ)?
        } else {
            ops::watch(ctx, dir)?
        };
        let read = if native {
            read_members(ctx, dir, handle)
        } else {
            watched(ctx, dir)
        };
        let result = read.and_then(|(revision, entries)| {
            let spans = listing_spans(&entries)?;
            let text = shown(&entries);
            Ok((Self { dir, handle, revision, entries, text }, spans))
        });
        if result.is_err() {
            ops::close(ctx, handle)?;
        }
        result
    }

    const fn listed(
        &self,
        source: Rd,
        spans: Vec<window::Span>,
    ) -> directory::Listing {
        directory::Listing { source, lines: self.entries.len() as u64, spans }
    }
}

fn listing_spans(entries: &[Entry]) -> Result<Vec<window::Span>, Error> {
    let limit = directory::MAX_SPANS as usize;
    let spans: Vec<_> = spans(entries).take(limit + 1).collect();
    if spans.len() > limit {
        return Err(Error::Invalid);
    }
    Ok(spans)
}

fn watched(ctx: &dyn Calls, dir: Rd) -> Result<(Revision, Vec<Entry>), Error> {
    let (_, cursor) = ops::since(ctx, 0)?;
    Ok((Revision::Events(cursor), listing(ctx, dir)?))
}

fn read_members(
    mut ctx: &dyn Calls,
    dir: Rd,
    handle: Handle,
) -> Result<(Revision, Vec<Entry>), Error> {
    let mut call = members::Call(&mut ctx, handle);
    let mut page = call.first()?;
    let version = page.version;
    let mut below = Vec::new();
    loop {
        below.extend(page.items.into_iter().map(|item| Entry {
            rd: NONE,
            name: item.name,
            container: item.directory,
            api: true,
        }));
        if !page.more {
            break;
        }
        page = call.more()?;
    }
    Ok((Revision::Directory(version), super::ordered(ctx, dir, below)?))
}
