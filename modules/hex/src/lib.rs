#![no_std]
#![forbid(unsafe_code)]
//! A leased hex projection over the Buffer byte capability.
//!
//! ```
//! let module = reovim_module_hex::boot("");
//! assert!(!module.drivers.is_empty());
//! ```

extern crate alloc;

mod cache;
mod pages;
mod projection;
mod source;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_hex_api::{hex, source_view};
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Handle, Hash, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::{encode, ops};
use reovim_text_api::{
    bytes, history, pages as paged, publish, readback, seen, text, translate,
    write_guard,
};

const OPEN: Flags = Flags::READ.union(Flags::WRITE);

struct View {
    source: Rd,
    held: Option<Handle>,
    readers: usize,
    revision: u64,
    cursor: u64,
    length: u64,
    cache: Vec<u8>,
    last: Option<cache::Change>,
    own: Option<u64>,
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    opener: Option<Rd>,
    made: u64,
    cookie: u64,
    views: BTreeMap<Rd, View>,
    handles: BTreeMap<u64, (Rd, bool)>,
    /// The source opened again for a [`Rights::LINK`] handle here: a
    /// Buffer keeps the unsaved head such a handle was opened on.
    anchors: BTreeMap<u64, Handle>,
}

fn released(state: &mut State, cookie: u64) -> Option<Rd> {
    let (rd, reader) = state.handles.remove(&cookie)?;
    let view = state.views.get_mut(&rd).filter(|_| reader)?;
    view.readers -= 1;
    (view.readers == 0).then_some(rd)
}

struct Hex {
    decls: [Decl; 10],
    state: RefCell<State>,
}

/// The hex Module, ready to load at `/module/hex`.
///
/// ```
/// let module = reovim_module_hex::boot("");
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn boot(_: &str) -> Booted {
    let driver = Rc::new(Hex {
        decls: [
            source_view::decl(),
            hex::decl(),
            text::decl(),
            history::decl(),
            publish::decl(),
            readback::decl(),
            paged::decl(),
            write_guard::decl(),
            seen::decl(),
            translate::decl(),
        ],
        state: RefCell::default(),
    });
    Booted { module: driver.clone(), drivers: alloc::vec![driver] }
}

impl Hex {
    fn registered(&self, ctx: &dyn Calls, source: Rd) -> Result<Rd, Error> {
        let apis = ops::info(ctx, source)?.apis;
        if ![bytes::hash(), history::hash(), publish::hash()]
            .iter()
            .all(|api| apis.contains(api))
        {
            return Err(Error::Unsupported);
        }
        let h = ops::watch(ctx, source)?;
        let initial = source::snapshot(ctx, h);
        let _ = ops::close(ctx, h);
        let initial = initial?;
        let (home, name) = {
            let mut state = self.state.borrow_mut();
            state.made = state.made.checked_add(1).ok_or(Error::NoSpace)?;
            (state.home.ok_or(Error::Gone)?, state.made.to_string())
        };
        let rd = ctx.register(DriverId(0), home, Some(&name))?;
        if let Err(error) = ctx.report(rd, OPEN, &self.decls[1..]) {
            let _ = ctx.unregister(rd);
            return Err(error);
        }
        self.state.borrow_mut().views.insert(
            rd,
            View {
                source,
                held: None,
                readers: 0,
                revision: initial.revision,
                cursor: 0,
                length: initial.length,
                cache: Vec::new(),
                last: None,
                own: None,
            },
        );
        Ok(rd)
    }

    fn opened(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        rights: Rights,
    ) -> Result<u64, Error> {
        let reader = rights.contains(Rights::READ);
        let first = self
            .state
            .borrow()
            .views
            .get(&rd)
            .filter(|v| reader && v.readers == 0)
            .map(|v| v.source);
        let held = first.map(|source| ops::watch(ctx, source)).transpose()?;
        let mut state = self.state.borrow_mut();
        if let Some(view) = state.views.get_mut(&rd) {
            view.readers += usize::from(reader);
            view.held = held.or(view.held);
        } else if state.opener != Some(rd) {
            return Err(Error::Gone);
        }
        state.cookie = state.cookie.checked_add(1).ok_or(Error::NoSpace)?;
        let cookie = state.cookie;
        state.handles.insert(cookie, (rd, reader));
        let source = state.views.get(&rd).map(|view| view.source);
        drop(state);
        let Some(source) = source.filter(|_| rights.contains(Rights::LINK))
        else {
            return Ok(cookie);
        };
        let anchor = ctx.open(source, Rights::READ | Rights::LINK);
        if anchor.is_err() {
            let _ = self.closed(ctx, cookie);
        }
        self.state.borrow_mut().anchors.insert(cookie, anchor?);
        Ok(cookie)
    }

    fn rd(&self, cookie: u64) -> Result<Rd, Error> {
        self.state.borrow().handles.get(&cookie).map(|h| h.0).ok_or(Error::Gone)
    }

    fn retired(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let view = self.state.borrow_mut().views.remove(&rd);
        if let Some(h) = view.and_then(|view| view.held) {
            let _ = ops::close(ctx, h);
        }
        ctx.unregister(rd)
    }

    fn closed(&self, ctx: &dyn Calls, cookie: u64) -> Result<(), Error> {
        let anchor = self.state.borrow_mut().anchors.remove(&cookie);
        ops::shut(ctx, anchor.as_slice());
        let retire = released(&mut self.state.borrow_mut(), cookie);
        retire.map_or(Ok(()), |rd| self.retired(ctx, rd))
    }

    fn called(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if api == source_view::hash() {
            return source_view::dispatch(self, ctx, rd, number, input);
        }
        if api == hex::hash() {
            return hex::dispatch(self, ctx, rd, number, input);
        }
        if api == text::hash() {
            return text::dispatch(self, ctx, rd, number, input);
        }
        if api == seen::hash() {
            return seen::dispatch(self, ctx, rd, number, input);
        }
        if api == paged::hash() {
            return paged::dispatch(self, ctx, rd, number, input);
        }
        if api == readback::hash() {
            return readback::dispatch(self, ctx, rd, number, input);
        }
        if api == translate::hash() {
            return translate::dispatch(self, ctx, rd, number, input);
        }
        self.forward(ctx, rd, api, number, input)
    }
}

impl source_view::Api for Hex {
    fn open(&self, ctx: &dyn Calls, _: Rd, source: Rd) -> Result<Rd, Error> {
        self.registered(ctx, source)
    }
}

impl hex::Api for Hex {
    fn snapshot(&self, ctx: &dyn Calls, rd: Rd) -> Result<hex::State, Error> {
        let snapshot = self.snapshot(ctx, rd)?;
        Ok(hex::State { revision: snapshot.revision, length: snapshot.length })
    }

    fn rows(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        page: hex::Page,
    ) -> Result<hex::Rows, Error> {
        self.rows(ctx, rd, &page)
    }
}

impl text::Api for Hex {
    fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edit: text::Edit,
    ) -> Result<(), Error> {
        self.replace(
            ctx,
            rd,
            &text::Many { expected: 0, edits: alloc::vec![edit] },
        )
        .map(|_| ())
    }

    fn replace_many(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        many: text::Many,
    ) -> Result<(), Error> {
        self.replace(ctx, rd, &many).map(|_| ())
    }
}

impl seen::Api for Hex {
    fn step(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        step: seen::Step,
    ) -> Result<(), Error> {
        self.forward(ctx, rd, seen::hash(), 0, &encode(&step)).map(|_| ())
    }

    fn replace_many(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        many: text::Many,
    ) -> Result<u64, Error> {
        self.replace(ctx, rd, &many)
    }
}

impl translate::Api for Hex {
    fn source_edits(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        change: text::Many,
    ) -> Result<Vec<bytes::Edit>, Error> {
        self.translated(ctx, rd, &change).map(|(_, edits)| edits)
    }
}

impl readback::Api for Hex {
    fn changed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<readback::Changed, Error> {
        self.changed(ctx, rd, expected)
    }
}

impl Module for Hex {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let rd = ctx.register(DriverId(0), home, Some("open"))?;
        ctx.report(rd, OPEN, &self.decls[..1])?;
        let mut state = self.state.borrow_mut();
        state.home = Some(home);
        state.opener = Some(rd);
        Ok(())
    }
}

impl Driver for Hex {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.opened(ctx, rd, rights).into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.rd(h).and_then(|rd| self.read(ctx, rd, at, len)).into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        self.rd(h)
            .and_then(|rd| self.called(ctx, rd, api, number, input))
            .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.closed(ctx, h).into()
    }
}
