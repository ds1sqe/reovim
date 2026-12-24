#![no_std]
#![forbid(unsafe_code)]
//! The bufferline: presentation over the editing window's cells.
//!
//! ```
//! let _plugin = reovim_plugin_bufferline::boot();
//! ```

extern crate alloc;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::fmt::Write as _;

use reovim_client_api::{BLOCK, one_line, open, window};
use reovim_client_region::{Region, Surface, bufferlist, drafted};
use reovim_kernel_interface::{
    Booted, Calls, Driver, DriverId, Error, Flags, Handle, Kind, Module, Rd,
    Reply, Rights,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops};
use reovim_text_api::text;

/// A bufferline Plugin over the Client's declared chrome region.
///
/// ```
/// let _plugin = reovim_plugin_bufferline::boot();
/// ```
#[must_use]
pub fn boot() -> Booted {
    let plugin = Rc::new(Bufferline::default());
    Booted { module: plugin.clone(), drivers: alloc::vec![plugin] }
}

#[derive(Default)]
struct Bufferline {
    surface: Surface,
    buffer: OnceCell<(Rd, Handle)>,
    cells: OnceCell<Cells>,
    text: RefCell<String>,
    spans: RefCell<Vec<window::Span>>,
    hide_single: Cell<bool>,
}

struct Cells {
    manager: Rd,
    drafts: Rd,
    option: Rd,
    tabs: Rd,
}

impl Module for Bufferline {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, "bufferline", &[])?;
        let buffer = drafted(ctx, None)?;
        ops::put(ctx, ops::lookup(ctx, buffer, "owner")?, encode(&home))?;
        let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE))?;
        self.buffer.set((buffer, h)).map_err(|_| Error::Busy)?;
        let at = |name| cell::resolve(ctx, ROOT, name);
        let options = ctx.register(DriverId(0), home, Some("options"))?;
        ctx.report(options, Flags::CONTAINER.union(Flags::READ), &[])?;
        let option =
            ctx.register(DriverId(0), options, Some("always_show_bufferline"))?;
        ctx.report(option, Flags::READ.union(Flags::WRITE), &[])?;
        let cells = Cells {
            option,
            tabs: at("/self/dev/tabs")?,
            manager: at("/self/dev/windows")?,
            drafts: at("/self/dev/buffers")?,
        };
        self.surface.watch(ctx, cells.option)?;
        self.surface.watch(ctx, cells.tabs)?;
        self.surface.watch(ctx, cells.manager)?;
        self.surface.watch(ctx, cells.drafts)?;
        self.cells.set(cells).map_err(|_| Error::Busy)
    }
}

impl Driver for Bufferline {
    fn open(&self, _: &dyn Calls, rd: Rd, _: Rights) -> Reply<u64> {
        Reply::ok(rd.0)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        handle: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        if self.cells.get().is_none_or(|cells| cells.option != Rd(handle)) {
            return self.surface.read(at, len, || self.framed(ctx));
        }
        let value: &[u8] =
            if self.hide_single.get() { b"false\n" } else { b"true\n" };
        Reply::ok(reovim_kernel_interface::part(value, at, len))
    }
    fn write(
        &self,
        ctx: &dyn Calls,
        handle: u64,
        at: u64,
        bytes: &[u8],
    ) -> Reply<usize> {
        self.option(ctx, Rd(handle), at, bytes).into()
    }
}

impl Bufferline {
    fn option(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        if at != 0 || self.cells.get().is_none_or(|cells| cells.option != rd) {
            return Err(Error::Invalid);
        }
        let value = core::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
        let hide = match value.trim() {
            "true" => false,
            "false" => true,
            _ => return Err(Error::Invalid),
        };
        if self.hide_single.replace(hide) != hide {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes.len())
    }

    fn labels(
        &self,
        ctx: &dyn Calls,
        cells: &Cells,
        view: &window::View,
        ask: &open::Ask,
    ) -> Result<(String, Vec<window::Span>), Error> {
        let (mut word, mut spans, listed) =
            row(ctx, &self.surface, cells.drafts, view, ask)?;
        if self.hide_single.get() && listed <= 1 {
            return Ok((String::new(), Vec::new()));
        }
        indicators(ctx, cells, &mut word, &mut spans)?;
        Ok((word, spans))
    }

    fn framed(&self, mut ctx: &dyn Calls) -> Result<Vec<u8>, Error> {
        let cells = self.cells.get().ok_or(Error::Closed)?;
        let window = Region::focused(ctx)?;
        let current = cell::resolve(ctx, window, "current")?;
        let ask = cell::resolve(ctx, window, "ask")?;
        self.surface.watch(ctx, current)?;
        self.surface.watch(ctx, ask)?;
        let bytes = ops::bytes(ctx, current)?;
        let word = if !self.surface.changed(ctx)? {
            self.text.borrow().clone()
        } else if bytes.is_empty() {
            self.spans.borrow_mut().clear();
            String::new()
        } else {
            let view: window::View = decode(&bytes)?;
            let ask: open::Ask = decode(&ops::bytes(ctx, ask)?)?;
            let (word, spans) = self.labels(ctx, cells, &view, &ask)?;
            *self.spans.borrow_mut() = spans;
            word
        };
        let &(buffer, h) = self.buffer.get().ok_or(Error::Closed)?;
        if *self.text.borrow() != word {
            let edit = text::Edit {
                at: 0,
                len: self.text.borrow().len() as u64,
                text: word.clone(),
            };
            text::Call(&mut ctx, h).replace(edit)?;
            *self.text.borrow_mut() = word;
        }
        Ok(encode(&window::View {
            over: if self.text.borrow().is_empty() {
                reovim_client_api::NONE
            } else {
                buffer
            },
            top: 0,
            cursor: 0,
            shape: BLOCK,
            spans: self.spans.borrow().clone(),
            status: String::new(),
        }))
    }
}

fn row(
    ctx: &dyn Calls,
    surface: &Surface,
    drafts: Rd,
    view: &window::View,
    ask: &open::Ask,
) -> Result<(String, Vec<window::Span>, usize), Error> {
    let mut labels = String::new();
    let mut spans = Vec::new();
    let mut listed = 0;
    for draft in ops::children(ctx, drafts)? {
        surface.watch(ctx, draft)?;
        listed += usize::from(bufferlist::listed(ctx, draft)?);
        match ops::lookup(ctx, draft, "owner") {
            Ok(rd) => surface.watch(ctx, rd)?,
            Err(Error::Invalid) => (),
            Err(error) => return Err(error),
        }
        let active = draft == view.over;
        let name = match bufferlist::entry(ctx, draft, view.over, ask)? {
            Some(entry) => entry.name,
            None if active && !ask.name.is_empty() => {
                listed += 1;
                ask.name.clone()
            }
            None => continue,
        };
        let mark = if active { "*" } else { "" };
        if !labels.is_empty() {
            labels.push_str("  ");
        }
        let from = labels.len() as u64;
        labels.push_str(mark);
        labels.push_str(&one_line(&name));
        if active {
            spans.push(window::Span {
                from,
                to: labels.len() as u64,
                style: reovim_sdk::sgr::BUFFERLINE_CURRENT,
            });
        }
    }
    Ok((labels, spans, listed))
}

fn indicators(
    ctx: &dyn Calls,
    cells: &Cells,
    word: &mut String,
    spans: &mut Vec<window::Span>,
) -> Result<(), Error> {
    use reovim_client_api::windows::windows;
    let tabs = ops::children(ctx, cells.tabs)?;
    if tabs.len() <= 1 {
        return Ok(());
    }
    let h = ctx.open(cells.manager, Rights::READ)?;
    let mut caller = ctx;
    let current = windows::Call(&mut caller, h).current();
    ops::close(ctx, h)?;
    let current = current?.tab;
    word.push_str("  ");
    for (index, tab) in tabs.into_iter().enumerate() {
        tab_indicator(word, spans, index, tab == current);
    }
    Ok(())
}

fn tab_indicator(
    word: &mut String,
    spans: &mut Vec<window::Span>,
    index: usize,
    active: bool,
) {
    let from = word.len() as u64;
    let _ = write!(word, "| {} ", index + 1);
    if active {
        spans.push(window::Span {
            from,
            to: word.len() as u64,
            style: reovim_sdk::sgr::BUFFERLINE_CURRENT,
        });
    }
}
