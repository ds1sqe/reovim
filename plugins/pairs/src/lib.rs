#![no_std]
#![forbid(unsafe_code)]
//! Owned insert suffixes, composed separately from Vim and syntax parsing.
//!
//! ```
//! let _plugin = reovim_plugin_pairs::boot();
//! ```

extern crate alloc;

mod pending;
mod policy;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use reovim_client_api::pairs::{self, PairDecision, PairKey};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Kind, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::ops;

use pending::Pending;
use policy::State;

/// Pair policy ready to load at `/self/pairs`; `pairs` defaults to true.
///
/// ```
/// let _service = reovim_plugin_pairs::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Loaded::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Loaded {
    option: Cell<Option<Rd>>,
    enabled: Cell<bool>,
    state: RefCell<State>,
    pending: RefCell<Option<Pending>>,
    saved: RefCell<Option<State>>,
    watched: Cell<Option<(Rd, Handle)>>,
    cursor: Cell<u64>,
    edits: Cell<usize>,
}

impl Module for Loaded {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.reset(ctx);
        let resolve = ctx.register(DriverId(0), home, Some("resolve"))?;
        ctx.report(resolve, Flags::READ, &[pairs::decl()])?;
        let option = ctx.register(DriverId(0), home, Some("pairs"))?;
        ctx.report(option, Flags::READ.union(Flags::WRITE), &[])?;
        self.option.set(Some(option));
        self.enabled.set(true);
        Ok(())
    }
}

impl Driver for Loaded {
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
        if self.option.get() != Some(Rd(h)) {
            return Reply::err(Error::Unsupported);
        }
        let text: &[u8] =
            if self.enabled.get() { b"true\n" } else { b"false\n" };
        let start = usize::try_from(at).unwrap_or(usize::MAX).min(text.len());
        Reply::ok(text[start..start.saturating_add(len).min(text.len())].into())
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
        if self.option.get() != Some(Rd(h)) || at != 0 {
            return Reply::err(Error::Invalid);
        }
        let enabled = match bytes {
            b"true" | b"true\n" => true,
            b"false" | b"false\n" => false,
            _ => return Reply::err(Error::Invalid),
        };
        self.enabled.set(enabled);
        self.reset(ctx);
        Reply::ok(bytes.len())
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api != pairs::hash() {
            return Reply::err(Error::Unsupported);
        }
        pairs::dispatch(self, ctx, Rd(h), method, input).into()
    }
}

impl pairs::Api for Loaded {
    fn before(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        key: PairKey,
    ) -> Result<PairDecision, Error> {
        if !self.enabled.get() {
            return Ok(policy::inactive());
        }
        self.watch(ctx, key.draft)?;
        if !self.observed(ctx)? {
            self.discard();
        }
        let bytes = current(ctx, key.draft, key.generation)?;
        let mut state = self.state.borrow_mut();
        let previous = state.clone();
        let mut reply = state.before(&key, &bytes)?;
        let saved = if reply.handled { previous } else { state.clone() };
        if self.pending.borrow().is_none() {
            *self.saved.borrow_mut() = Some(saved);
        }
        reply.generation = key.generation;
        self.edits.set(usize::from(!reply.handled));
        Ok(reply)
    }

    fn accepted(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        key: PairKey,
    ) -> Result<bool, Error> {
        if !self.enabled.get() {
            return Ok(false);
        }
        if !self.observed(ctx)? {
            return Err(Error::Stale);
        }
        let bytes = current(ctx, key.draft, key.generation)?;
        self.state.borrow_mut().accept(&key, &bytes)?;
        self.recorded(&key)
    }

    fn poll(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        draft: Rd,
    ) -> Result<PairDecision, Error> {
        if !self.enabled.get() {
            return Ok(policy::inactive());
        }
        if self.watched.get().is_none_or(|(rd, _)| rd != draft) {
            return Err(Error::Stale);
        }
        if !self.observed(ctx)? {
            return Err(Error::Stale);
        }
        let mut pending =
            self.pending.borrow_mut().take().ok_or(Error::Invalid)?;
        let result = self.advance(ctx, draft, &mut pending);
        if !matches!(result, Ok(true)) {
            *self.pending.borrow_mut() = Some(pending);
            return result.and(Err(Error::Busy));
        }
        let bytes = current(ctx, draft, pending.generation)?;
        let (state, reply) = pending.finish(&bytes)?;
        *self.state.borrow_mut() = state;
        self.edits.set(usize::from(reply.edit));
        Ok(reply)
    }

    fn clear(&self, ctx: &dyn Calls, _: Rd, draft: Rd) -> Result<(), Error> {
        if self.watched.get().is_some_and(|(rd, _)| rd == draft) {
            self.reset(ctx);
        }
        Ok(())
    }
}

fn generation(mut ctx: &dyn Calls, draft: Rd) -> Result<u64, Error> {
    let h = ctx.open(draft, Rights::READ)?;
    let result = reovim_client_api::draft::Call(&mut ctx, h).generation();
    let _ = ops::close(ctx, h);
    result
}

fn current(
    ctx: &dyn Calls,
    draft: Rd,
    expected: u64,
) -> Result<Vec<u8>, Error> {
    if generation(ctx, draft)? != expected {
        return Err(Error::Stale);
    }
    let bytes = ops::bytes(ctx, draft)?;
    if generation(ctx, draft)? != expected {
        return Err(Error::Stale);
    }
    Ok(bytes)
}

fn read_nodes(
    mut ctx: &dyn Calls,
    key: &PairKey,
) -> Result<Option<reovim_syntax_api::view::Nodes>, Error> {
    let result = ops::lookup(ctx, key.draft, "syntax").and_then(|rd| {
        let h = ctx.open(rd, Rights::READ)?;
        let result = reovim_syntax_api::view::Call(&mut ctx, h).node(key.at);
        let _ = ops::close(ctx, h);
        result
    });
    match result {
        Ok(answer) => Ok(Some(answer)),
        Err(Error::Invalid | Error::Unsupported | Error::Gone) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Loaded {
    fn discard(&self) {
        *self.state.borrow_mut() = State::default();
        self.pending.borrow_mut().take();
        self.saved.borrow_mut().take();
    }

    fn recorded(&self, key: &PairKey) -> Result<bool, Error> {
        let mut pending = match self.pending.borrow_mut().take() {
            Some(pending) => pending,
            None => Pending::new(
                self.saved.borrow_mut().take().ok_or(Error::Invalid)?,
                key.at,
            ),
        };
        pending.accepted(key)?;
        *self.pending.borrow_mut() = Some(pending);
        Ok(true)
    }

    fn advance(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
        pending: &mut Pending,
    ) -> Result<bool, Error> {
        if generation(ctx, draft)? != pending.generation {
            return Err(Error::Stale);
        }
        let key = pending.key(draft)?;
        let nodes = read_nodes(ctx, &key)?;
        if generation(ctx, draft)? != pending.generation
            || !self.observed(ctx)?
        {
            return Err(Error::Stale);
        }
        pending.advance(&key, nodes.as_ref())
    }

    fn reset(&self, ctx: &dyn Calls) {
        self.discard();
        self.edits.set(0);
        if let Some((_, h)) = self.watched.take() {
            let _ = ops::close(ctx, h);
        }
    }

    fn watch(&self, ctx: &dyn Calls, draft: Rd) -> Result<(), Error> {
        if self.watched.get().is_some_and(|(rd, _)| rd == draft) {
            return Ok(());
        }
        self.reset(ctx);
        let h = ops::watch(ctx, draft)?;
        self.watched.set(Some((draft, h)));
        let (_, cursor) = ops::since(ctx, 0)?;
        self.cursor.set(cursor);
        Ok(())
    }

    fn observed(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let (events, cursor) = ops::since(ctx, self.cursor.get())?;
        self.cursor.set(cursor);
        let draft = self.watched.get().ok_or(Error::Gone)?.0;
        let modifies = events
            .iter()
            .filter(|e| e.rd == draft && e.kind == Kind::Modify)
            .count();
        let lost = events.iter().any(|e| {
            e.kind == Kind::Overflow || e.rd == draft && e.kind == Kind::Gone
        });
        Ok(!lost && modifies == self.edits.replace(0))
    }
}
