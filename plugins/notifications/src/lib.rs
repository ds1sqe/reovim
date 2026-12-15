#![no_std]
#![forbid(unsafe_code)]
//! Notifications over the log and declared Plugin message streams.
//!
//! ```
//! let _plugin = reovim_plugin_notifications::boot();
//! ```

extern crate alloc;

mod sources;

use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::fmt::Write as _;

use reovim_client_api::chrome::notification;
use reovim_client_api::{BLOCK, NONE, part, window};
use reovim_client_region::Surface;
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Kind, Module,
    Rd, Reply,
};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

/// Attach notifications with 256 history entries, retained after fade.
/// At most 64 KiB total; each entry has at most 4096 UTF-8 bytes.
/// Oldest entries are evicted on either bound.
///
/// ```
/// let _plugin = reovim_plugin_notifications::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Notifications::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Notifications {
    surface: Surface,
    cells: OnceCell<Cells>,
    state: RefCell<State>,
    processing: Cell<bool>,
}

struct Cells {
    view: Rd,
    text: Rd,
    history: Rd,
    clock: Rd,
    plugins: Rd,
}

#[derive(Default)]
struct State {
    sources: Vec<sources::Source>,
    homes: Vec<(Rd, Option<Handle>)>,
    cursor: u64,
    started: bool,
    visible: String,
    owner: Option<Rd>,
    until: u64,
    history: VecDeque<String>,
    generation: u64,
    history_bytes: usize,
}

impl Module for Notifications {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let view = self.surface.attach(
            ctx,
            home,
            "notification",
            &[notification::decl()],
        )?;
        ctx.report(
            view,
            Flags::READ.union(Flags::WRITE),
            &[notification::decl()],
        )?;
        let text = ctx.register(DriverId(0), home, Some("text"))?;
        ctx.report(text, Flags::READ, &[])?;
        let history = ctx.register(DriverId(0), home, Some("history"))?;
        ctx.report(history, Flags::READ, &[])?;
        let plugins = cell::resolve(ctx, ROOT, "/self")?;
        let _watching = ops::watch(ctx, plugins)?;
        self.cells
            .set(Cells {
                view,
                text,
                history,
                clock: cell::resolve(ctx, ROOT, "/self/dev/clock")?,
                plugins,
            })
            .map_err(|_| Error::Busy)
    }
}

impl Driver for Notifications {
    fn open(
        &self,
        _: &dyn Calls,
        rd: Rd,
        _: reovim_kernel_interface::Rights,
    ) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.processing.get() {
            return Reply::err(Error::Busy);
        }
        let Some(cells) = self.cells.get() else {
            return Reply::err(Error::Closed);
        };
        if Rd(cookie) == cells.view {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        let state = self.state.borrow();
        if Rd(cookie) == cells.text {
            return Reply::ok(part(state.visible.as_bytes(), at, len));
        }
        if Rd(cookie) == cells.history {
            let text: String = state.history.iter().cloned().collect();
            return Reply::ok(part(text.as_bytes(), at, len));
        }
        Reply::err(Error::Unsupported)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        cookie: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if api == notification::hash() {
            return notification::dispatch(
                self,
                ctx,
                Rd(cookie),
                number,
                input,
            )
            .into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl notification::Api for Notifications {
    fn deadline(&self, _: &dyn Calls, _: Rd) -> Result<u64, Error> {
        if self.processing.get() {
            return Err(Error::Busy);
        }
        Ok(self.state.borrow().until)
    }

    fn remember(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        entry: notification::Entry,
    ) -> Result<(), Error> {
        if self.processing.get() {
            return Err(Error::Busy);
        }
        if entry.level > 7
            || entry.source.is_empty()
            || entry.source.chars().any(char::is_whitespace)
        {
            return Err(Error::Invalid);
        }
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let text = reovim_sdk::sgr::plain(entry.text.as_bytes());
        let text = String::from_utf8_lossy(&text);
        self.state.borrow_mut().remember(&entry.source, entry.level, &text);
        ctx.changed(cells.history, Kind::Modify)
    }
}

impl Notifications {
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        self.processing.set(true);
        let mut state = self.state.take();
        let result = self.update(ctx, &mut state);
        self.state.replace(state);
        self.processing.set(false);
        result
    }

    fn update(
        &self,
        ctx: &dyn Calls,
        state: &mut State,
    ) -> Result<Vec<u8>, Error> {
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let now: u64 = decode(&ops::bytes(ctx, cells.clock)?)?;
        let generation = state.generation;
        if state.until != 0 && now >= state.until {
            // Expiry uses local state only; source events are independent.
            state.dismiss();
        } else {
            Self::collect(ctx, cells, state, now)?;
        }
        if generation != state.generation {
            ctx.changed(cells.history, Kind::Modify)?;
        }
        Ok(encode(&window::View {
            over: if state.visible.is_empty() { NONE } else { cells.text },
            top: 0,
            cursor: 0,
            shape: BLOCK,
            spans: Vec::new(),
            status: String::new(),
        }))
    }

    fn collect(
        ctx: &dyn Calls,
        cells: &Cells,
        state: &mut State,
        now: u64,
    ) -> Result<(), Error> {
        let (events, cursor) = ops::since(ctx, state.cursor)?;
        state.cursor = cursor;
        let gap = events.iter().any(|e| e.kind == Kind::Overflow);
        let scan = !state.started
            || gap
            || events.iter().any(|e| {
                e.rd == cells.plugins || state.homes.iter().any(|h| h.0 == e.rd)
            });
        let fresh = if scan {
            sources::discover(ctx, cells.plugins, state)?
        } else {
            Vec::new()
        };
        let mut sources = core::mem::take(&mut state.sources);
        sources::collect(
            ctx,
            &mut sources,
            state,
            now,
            &events,
            &fresh,
            !state.started || gap,
        );
        state.sources = sources;
        state.started = true;
        Ok(())
    }
}

impl State {
    fn dismiss(&mut self) {
        self.owner = None;
        self.visible.clear();
        self.until = 0;
    }

    fn admit(&mut self, source: &str, level: u8, text: &str, now: u64) {
        let text = reovim_sdk::sgr::plain(text.as_bytes());
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().next().unwrap_or("");
        let line = &line[..line.floor_char_boundary(4096)];
        self.owner = None;
        self.visible = String::from(line);
        self.until = now.saturating_add(3_000_000_000);
        self.remember(source, level, &text);
    }

    fn remember(&mut self, source: &str, level: u8, text: &str) {
        let mut entry = format!(
            "{source} [{}] ",
            reovim_sdk::log::LEVELS[usize::from(level.min(7))]
        );
        let _ = writeln!(entry, "{text}");
        if entry.len() > 4096 {
            let end = entry.floor_char_boundary(4096 - " [truncated]\n".len());
            entry.truncate(end);
            entry.push_str(" [truncated]\n");
        }
        self.generation = self.generation.wrapping_add(1);
        self.history_bytes += entry.len();
        self.history.push_back(entry);
        while self.history.len() > 256 || self.history_bytes > 65536 {
            self.history_bytes -=
                self.history.pop_front().map_or(0, |old| old.len());
        }
    }
}
