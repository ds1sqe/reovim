#![no_std]
#![forbid(unsafe_code)]
//! Passive continuation hints over the active owner's typed keymap.

extern crate alloc;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::fmt::Write as _;
use reovim_client_api::chrome::{keymap, regions, whichkey};
use reovim_client_api::{BLOCK, NONE, part, window};
use reovim_client_region::{Region, Surface};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Hash, Kind, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::{cell, decode, encode, ops, walk::ROOT};

/// Attach a passive which-key drawer; it never resolves or releases keys.
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Whichkey::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Whichkey {
    surface: Surface,
    cells: OnceCell<Cells>,
    state: RefCell<State>,
    busy: Cell<bool>,
}

struct Cells {
    view: Rd,
    text: Rd,
    manager: Rd,
    clock: Rd,
}

#[derive(Default)]
struct State {
    source: Option<(Rd, Handle)>,
    cursor: Option<u64>,
    hints: Option<keymap::Hints>,
    deadline: u64,
    text: String,
}

impl Module for Whichkey {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        let view =
            self.surface.attach(ctx, home, "whichkey", &[whichkey::decl()])?;
        let text = ctx.register(DriverId(0), home, Some("text"))?;
        ctx.report(text, Flags::READ, &[])?;
        let manager = cell::resolve(ctx, ROOT, "/self/dev/windows")?;
        self.surface.watch(ctx, manager)?;
        self.cells
            .set(Cells {
                view,
                text,
                manager,
                clock: cell::resolve(ctx, ROOT, "/self/dev/clock")?,
            })
            .map_err(|_| Error::Busy)
    }
}

impl Driver for Whichkey {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.busy.get() {
            return Reply::err(Error::Busy);
        }
        let Some(cells) = self.cells.get() else {
            return Reply::err(Error::Closed);
        };
        if Rd(rd) == cells.view {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        if Rd(rd) == cells.text {
            return Reply::ok(part(
                self.state.borrow().text.as_bytes(),
                at,
                len,
            ));
        }
        Reply::err(Error::Unsupported)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        rd: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if self.cells.get().is_some_and(|cells| cells.view == Rd(rd))
            && api == whichkey::hash()
        {
            return whichkey::dispatch(self, ctx, Rd(rd), method, input).into();
        }
        Reply::err(Error::Unsupported)
    }
}

impl whichkey::Api for Whichkey {
    fn deadline(&self, _: &dyn Calls, _: Rd) -> Result<u64, Error> {
        if self.busy.get() {
            return Err(Error::Busy);
        }
        Ok(self.state.borrow().deadline)
    }
}

impl Whichkey {
    fn framed(&self, ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        self.busy.set(true);
        let mut state = self.state.take();
        let result = self.update(ctx, &mut state);
        self.state.replace(state);
        self.busy.set(false);
        result
    }

    fn update(&self, ctx: &dyn Calls, s: &mut State) -> Result<Vec<u8>, Error> {
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let before = core::mem::take(&mut s.text);
        let first = s.cursor.is_none();
        let (events, cursor) = ops::since(ctx, s.cursor.unwrap_or(0))?;
        s.cursor = Some(cursor);
        let gap = events.iter().any(|e| e.kind == Kind::Overflow);
        let window = Region::focused(ctx)?;
        let context = cell::resolve(ctx, window, "context")?;
        self.surface.watch(ctx, context)?;
        let changed = first
            || gap
            || events
                .iter()
                .any(|event| event.rd == cells.manager || event.rd == context);
        let rebound = if changed {
            let context: regions::Context = decode(&ops::bytes(ctx, context)?)?;
            s.bind(ctx, context.keymap)?
        } else {
            false
        };
        if first
            || gap
            || rebound
            || events.iter().any(|e| s.source.is_some_and(|(rd, _)| e.rd == rd))
        {
            s.refresh(ctx)?;
        }
        s.text = s.present(ctx, cells.clock, !before.is_empty())?;
        if s.text != before {
            ctx.changed(cells.text, Kind::Modify)?;
        }
        Ok(encode(&window::View {
            over: if s.text.is_empty() { NONE } else { cells.text },
            top: 0,
            cursor: 0,
            shape: BLOCK,
            spans: Vec::new(),
            status: String::new(),
        }))
    }
}

impl State {
    fn present(
        &mut self,
        ctx: &dyn Calls,
        clock: Rd,
        visible: bool,
    ) -> Result<String, Error> {
        if self.deadline == 0 && visible {
            return Ok(render(self.hints.as_ref()));
        }
        if self.deadline == 0 {
            return Ok(String::new());
        }
        let now: u64 = decode(&ops::bytes(ctx, clock)?)?;
        if now < self.deadline {
            return Ok(String::new());
        }
        self.deadline = 0;
        Ok(render(self.hints.as_ref()))
    }

    fn bind(&mut self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        if self.source.map_or(NONE, |(rd, _)| rd) == rd {
            return Ok(false);
        }
        if let Some((_, h)) = self.source.take() {
            ops::shut(ctx, &[h]);
        }
        self.hints = None;
        self.deadline = 0;
        self.text.clear();
        if rd != NONE {
            self.source = Some((rd, ops::watch(ctx, rd)?));
        }
        Ok(true)
    }

    fn refresh(&mut self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let Some((_, h)) = self.source else {
            self.hints = None;
            self.deadline = 0;
            return Ok(());
        };
        let hints = match keymap::Call(&mut ctx, h).current() {
            Ok(hints) => hints,
            Err(Error::Gone | Error::Closed | Error::Invalid) => {
                self.bind(ctx, NONE)?;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let changed = self.hints.as_ref().is_none_or(|old| {
            old.prefix != hints.prefix || old.since != hints.since
        });
        if hints.prefix.is_empty() {
            self.deadline = 0;
            self.text.clear();
        } else if changed {
            self.deadline = hints.since.saturating_add(500_000_000);
        }
        self.hints = Some(hints);
        Ok(())
    }
}

fn render(hints: Option<&keymap::Hints>) -> String {
    let Some(hints) = hints.filter(|h| !h.prefix.is_empty()) else {
        return String::new();
    };
    let mut text = escaped(&hints.prefix);
    for binding in hints.bindings.iter().take(8) {
        let doc = binding.doc.lines().next().unwrap_or("");
        let _ = write!(text, "\n{}  {}", escaped(&binding.keys), escaped(doc));
    }
    text
}

fn escaped(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                alloc::vec![c]
            }
        })
        .collect()
}
