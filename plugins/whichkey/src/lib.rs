#![no_std]
#![forbid(unsafe_code)]
//! Passive continuation hints over the active owner's typed keymap.

extern crate alloc;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use reovim_client_api::chrome::{keymap, regions, whichkey};
use reovim_client_api::width;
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
    size: Rd,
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
                size: cell::resolve(
                    ctx,
                    ROOT,
                    "/self/dev/regions/whichkey/size",
                )?,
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
        if changed {
            let context: regions::Context = decode(&ops::bytes(ctx, context)?)?;
            s.bind(ctx, context.keymap)?;
        }
        if changed
            || events.iter().any(|e| e.rd == cells.size)
            || events.iter().any(|e| s.source.is_some_and(|(rd, _)| e.rd == rd))
        {
            s.refresh(ctx)?;
        }
        let mut spans = Vec::new();
        if s.ready(ctx, cells.clock)? {
            let size = self.surface.region()?.size(ctx)?;
            s.text = render(s.hints.as_ref(), &size, &mut spans);
        }
        if s.text != before {
            ctx.changed(cells.text, Kind::Modify)?;
        }
        Ok(encode(&window::View {
            over: if s.text.is_empty() { NONE } else { cells.text },
            top: 0,
            cursor: 0,
            shape: BLOCK,
            spans,
            status: String::new(),
        }))
    }
}

impl State {
    fn ready(&mut self, ctx: &dyn Calls, clock: Rd) -> Result<bool, Error> {
        if self.deadline != 0
            && decode::<u64>(&ops::bytes(ctx, clock)?)? < self.deadline
        {
            return Ok(false);
        }
        self.deadline = 0;
        Ok(self.hints.as_ref().is_some_and(|h| !h.bindings.is_empty()))
    }

    fn bind(&mut self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        if self.source.map_or(NONE, |(rd, _)| rd) == rd {
            return Ok(());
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
        Ok(())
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
        if hints.since == 0 {
            self.deadline = 0;
            self.text.clear();
        } else if changed {
            self.deadline = hints.since.saturating_add(200_000_000);
        }
        self.hints = Some(hints);
        Ok(())
    }
}

struct Entry {
    text: String,
    cells: usize,
    enabled: bool,
}

impl Entry {
    fn new(binding: &keymap::Binding) -> Self {
        let doc = binding.doc.lines().next().unwrap_or("");
        let text =
            alloc::format!("{}  {}", escaped(&binding.keys), escaped(doc));
        let cells = text.chars().map(width).sum();
        Self { text, cells, enabled: binding.enabled }
    }

    fn append(&self, text: &mut String, spans: &mut Vec<window::Span>) {
        let from = text.len();
        text.push_str(&self.text);
        if !self.enabled {
            spans.push(window::Span {
                from: from as u64,
                to: text.len() as u64,
                style: reovim_client_api::DIM,
            });
        }
    }
}

fn render(
    hints: Option<&keymap::Hints>,
    size: &window::Size,
    spans: &mut Vec<window::Span>,
) -> String {
    let Some(hints) = hints else { return String::new() };
    let rows = usize::try_from(size.rows).unwrap_or(usize::MAX);
    let cols = usize::try_from(size.cols).unwrap_or(usize::MAX);
    let total = hints.bindings.len();
    if rows <= 1 {
        return alloc::format!("… {total} more");
    }
    let mut text = if hints.prefix.is_empty() {
        String::from("keys")
    } else {
        escaped(&hints.prefix)
    };
    let mut entries: Vec<_> = hints.bindings.iter().map(Entry::new).collect();
    let stride = entries.iter().map(|e| e.cells).max().unwrap_or(0) + 2;
    let columns = (cols.saturating_add(2) / stride).max(1);
    let height = total.div_ceil(columns).min(rows - 1);
    let capacity = height.saturating_mul(columns);
    if total > capacity {
        entries.sort_by_key(|e| !e.enabled);
        entries.truncate(capacity - 1);
        entries.push(Entry {
            text: alloc::format!("… {} more", total - entries.len()),
            cells: 0,
            enabled: true,
        });
    }
    for row in 0..height {
        text.push('\n');
        let mut padding = 0;
        for entry in entries.iter().skip(row).step_by(height) {
            text.extend(core::iter::repeat_n(' ', padding));
            entry.append(&mut text, spans);
            padding = stride - entry.cells;
        }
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
