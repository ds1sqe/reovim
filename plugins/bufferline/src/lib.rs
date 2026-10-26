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
use core::cell::{OnceCell, RefCell};

use reovim_client_api::{BLOCK, open, window};
use reovim_client_region::{Region, Surface, bufferlist, drafted};
use reovim_kernel_interface::{
    Booted, Calls, Driver, Error, Handle, Module, Rd, Reply, Rights,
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
}

struct Cells {
    manager: Rd,
    drafts: Rd,
}

impl Module for Bufferline {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.surface.attach(ctx, home, "bufferline", &[])?;
        let buffer = drafted(ctx, None)?;
        ops::put(ctx, ops::lookup(ctx, buffer, "owner")?, encode(&home))?;
        let h = ctx.open(buffer, Rights::READ.union(Rights::WRITE))?;
        self.buffer.set((buffer, h)).map_err(|_| Error::Busy)?;
        let at = |name| cell::resolve(ctx, ROOT, name);
        let cells = Cells {
            manager: at("/self/dev/windows")?,
            drafts: at("/self/dev/buffers")?,
        };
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
        _: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.surface.read(at, len, || self.framed(ctx))
    }
}

impl Bufferline {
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
            let (word, spans) =
                row(ctx, &self.surface, cells.drafts, &view, &ask)?;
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
            over: buffer,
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
) -> Result<(String, Vec<window::Span>), Error> {
    let mut labels = String::new();
    let mut spans = Vec::new();
    for draft in ops::children(ctx, drafts)? {
        surface.watch(ctx, draft)?;
        match ops::lookup(ctx, draft, "owner") {
            Ok(rd) => surface.watch(ctx, rd)?,
            Err(Error::Invalid) => (),
            Err(error) => return Err(error),
        }
        let Some(entry) = bufferlist::entry(ctx, draft, view.over, ask)? else {
            continue;
        };
        let active = draft == view.over;
        let name = entry.name;
        let mark = if active { "*" } else { "" };
        if !labels.is_empty() {
            labels.push_str("  ");
        }
        let from = labels.len() as u64;
        labels.push_str(mark);
        labels.push_str(&name);
        if active {
            spans.push(window::Span {
                from,
                to: labels.len() as u64,
                style: reovim_sdk::sgr::BUFFERLINE_CURRENT,
            });
        }
    }
    Ok((labels, spans))
}
