#![no_std]
#![forbid(unsafe_code)]
//! The shared command line, owned by a chrome region.
//!
//! ```
//! let _plugin = reovim_plugin_minibuffer::boot();
//! ```

extern crate alloc;

mod line;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use reovim_client_api::chrome::{minibuffer, prompt, regions};
use reovim_client_api::{BAR, Key, NONE, part, resolver, window};
use reovim_client_region::Surface;
use reovim_client_sh::Act;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::{cell, encode, ops, walk::ROOT};

use line::Editing;

/// A portable minibuffer Plugin using the declared owner callbacks.
///
/// ```
/// let _plugin = reovim_plugin_minibuffer::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Minibuffer::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Minibuffer {
    surface: Surface,
    cells: OnceCell<Cells>,
    state: RefCell<State>,
}

struct Cells {
    view: Rd,
    text: Rd,
    regions: Rd,
}

#[derive(Default)]
struct State {
    active: Option<Session>,
    processing: bool,
    history: BTreeMap<String, Editing>,
    text: String,
}

struct Session {
    owner: Rd,
    h: Handle,
    watching: Handle,
    label: String,
    history: String,
    editing: Editing,
}

impl Module for Minibuffer {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, "minibuffer", &[])?;
        let view = ops::lookup(ctx, home, "view")?;
        ctx.report(view, Flags::READ, &[resolver::decl()])?;
        let text = ctx.register(DriverId(0), home, Some("text"))?;
        ctx.report(text, Flags::READ, &[])?;
        let line = ctx.register(DriverId(0), home, Some("line"))?;
        ctx.report(line, Flags::WRITE, &[minibuffer::decl()])?;
        self.cells
            .set(Cells {
                view,
                text,
                regions: cell::resolve(ctx, ROOT, "/self/dev/regions")?,
            })
            .map_err(|_| Error::Busy)
    }
}

impl Driver for Minibuffer {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let Some(cells) = self.cells.get() else {
            return Reply::err(Error::Closed);
        };
        if Rd(cookie) == cells.view {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        Reply::ok(part(self.state.borrow().text.as_bytes(), at, len))
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == minibuffer::hash() {
            return minibuffer::dispatch(self, ctx, Rd(cookie), number, input)
                .into();
        }
        if api == resolver::hash() {
            return resolver::dispatch(self, ctx, Rd(cookie), number, input)
                .into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl minibuffer::Api for Minibuffer {
    fn open(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        args: minibuffer::Open,
    ) -> Result<(), Error> {
        if args.prompt.len() > 64
            || args.history.len() > 64
            || args.text.len() > 4096
        {
            return Err(Error::Invalid);
        }
        if self.state.borrow().active.is_some()
            || self.state.borrow().processing
        {
            return Err(Error::Busy);
        }
        if !ops::info(ctx, args.owner)?.apis.contains(&prompt::hash()) {
            return Err(Error::Invalid);
        }
        let h = ctx.open(args.owner, Rights::READ.union(Rights::WRITE))?;
        let watching = match ops::watch(ctx, args.owner) {
            Ok(h) => h,
            Err(error) => {
                ops::shut(ctx, &[h]);
                return Err(error);
            }
        };
        let view = self.cells.get().ok_or(Error::Closed)?.view;
        if let Err(error) = self.focus(ctx, view) {
            ops::shut(ctx, &[h, watching]);
            return Err(error);
        }
        let mut state = self.state.borrow_mut();
        let mut editing =
            state.history.remove(&args.history).unwrap_or_default();
        editing.begin(&args.text);
        state.active = Some(Session {
            owner: args.owner,
            h,
            watching,
            label: args.prompt,
            history: args.history,
            editing,
        });
        drop(state);
        ctx.changed(view, reovim_kernel_interface::Kind::Modify)
    }
}

impl resolver::Api for Minibuffer {
    fn resolve(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        input: resolver::Input,
    ) -> Result<resolver::Outcome, Error> {
        self.input(ctx, &input)?;
        Ok(resolver::Outcome::Nothing)
    }
}

impl Minibuffer {
    fn focus(&self, mut ctx: &dyn Calls, view: Rd) -> Result<(), Error> {
        let rd = self.cells.get().ok_or(Error::Closed)?.regions;
        let h = ctx.open(rd, Rights::WRITE)?;
        let result = regions::Call(&mut ctx, h).focus(view);
        ops::close(ctx, h)?;
        result
    }

    fn input(
        &self,
        ctx: &dyn Calls,
        input: &resolver::Input,
    ) -> Result<(), Error> {
        let mut state = self.state.borrow_mut();
        if state.processing {
            return Err(Error::Busy);
        }
        let mut session = state.active.take().ok_or(Error::Invalid)?;
        state.processing = true;
        drop(state);
        let result = Self::acted(ctx, &mut session, input);
        self.state.borrow_mut().processing = false;
        match result {
            Ok(Act::Submit(text)) => self.ended(ctx, session, Some(text)),
            Ok(Act::Quit) => self.ended(ctx, session, None),
            other => {
                self.state.borrow_mut().active = Some(session);
                other.map(|_| ())
            }
        }
    }

    fn acted(
        mut ctx: &dyn Calls,
        session: &mut Session,
        input: &resolver::Input,
    ) -> Result<Act, Error> {
        let Some(key) = Key::of(input.press.key) else {
            return Ok(Act::Nothing);
        };
        let before = session.editing.clone();
        let act = session.editing.key(key);
        if matches!(act, Act::Complete) {
            let text = String::from(session.editing.line.text());
            let found = prompt::Call(&mut ctx, session.h).complete(text)?;
            session.editing.offer(found)?;
        }
        if matches!(act, Act::Submit(_) | Act::Quit) {
            return Ok(act);
        }
        let text = session.editing.line.text();
        if text.len() > 4096 {
            session.editing = before;
            return Err(Error::Invalid);
        }
        if before.line.text() != text
            && let Err(error) =
                prompt::Call(&mut ctx, session.h).changed(String::from(text))
        {
            session.editing = before;
            return Err(error);
        }
        Ok(act)
    }

    fn ended(
        &self,
        mut ctx: &dyn Calls,
        mut session: Session,
        submitted: Option<String>,
    ) -> Result<(), Error> {
        if submitted.is_none() {
            // As Vim: a line that was left is in the history too.
            session.editing.line.key(Key::Enter);
        }
        session.editing.begin("");
        self.state
            .borrow_mut()
            .history
            .insert(session.history, session.editing);
        let focused = self.focus(ctx, NONE);
        let result = match submitted {
            Some(text) => prompt::Call(&mut ctx, session.h).submit(text),
            None => prompt::Call(&mut ctx, session.h).cancel(),
        };
        ops::shut(ctx, &[session.h, session.watching]);
        focused.and(result)
    }

    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let cols = self.surface.region()?.size(ctx)?.cols.max(1);
        let gone = self
            .state
            .borrow()
            .active
            .as_ref()
            .is_some_and(|session| ops::info(ctx, session.owner).is_err());
        if gone {
            let session =
                self.state.borrow_mut().active.take().ok_or(Error::Gone)?;
            ops::shut(ctx, &[session.h, session.watching]);
            self.focus(ctx, NONE)?;
        }
        let mut state = self.state.borrow_mut();
        let (text, cursor) = state.active.as_ref().map_or_else(
            || (String::new(), 0),
            |session| session.editing.render(&session.label),
        );
        let over = if state.active.is_some() { cells.text } else { NONE };
        let top = line::start(&text, cursor, cols);
        state.text = text;
        Ok(encode(&window::View {
            over,
            top,
            cursor: cursor as u64,
            shape: BAR,
            spans: Vec::new(),
            status: String::new(),
        }))
    }
}
