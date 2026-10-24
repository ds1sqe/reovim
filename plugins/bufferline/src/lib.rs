#![no_std]
#![forbid(unsafe_code)]
//! The bufferline: presentation over the editing window's cells.
//!
//! ```
//! let _plugin = reovim_plugin_bufferline::boot();
//! ```

extern crate alloc;

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};

use reovim_client_api::{BLOCK, NONE, open, window};
use reovim_client_region::{Surface, drafted};
use reovim_kernel_interface::{
    Booted, Calls, Driver, Error, Handle, Module, Rd, Reply, Rights,
};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops};
use reovim_text_api::{history, text};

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
}

struct Cells {
    current: Rd,
    drafts: Rd,
    ask: Rd,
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
            current: at("/self/dev/windows/0/current")?,
            drafts: at("/self/dev/buffers")?,
            ask: at("/self/dev/windows/0/ask")?,
        };
        self.surface.watch(ctx, cells.current)?;
        self.surface.watch(ctx, cells.ask)?;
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
        let bytes = ops::bytes(ctx, cells.current)?;
        let word = if !self.surface.changed(ctx)? {
            self.text.borrow().clone()
        } else if bytes.is_empty() {
            String::new()
        } else {
            let view: window::View = decode(&bytes)?;
            let ask: open::Ask = decode(&ops::bytes(ctx, cells.ask)?)?;
            row(ctx, &self.surface, cells.drafts, &view, &ask)?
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
            spans: Vec::new(),
            status: String::new(),
        }))
    }
}

fn row(
    mut ctx: &dyn Calls,
    surface: &Surface,
    drafts: Rd,
    view: &window::View,
    ask: &open::Ask,
) -> Result<String, Error> {
    let mut labels = Vec::new();
    for draft in ops::children(ctx, drafts)? {
        if owned(ctx, surface, draft)? {
            continue;
        }
        surface.watch(ctx, draft)?;
        let source = match ops::lookup(ctx, draft, "source") {
            Ok(rd) => Some(decode::<Rd>(&ops::bytes(ctx, rd)?)?),
            Err(Error::Invalid) => None,
            Err(error) => return Err(error),
        };
        let h = ctx.open(draft, Rights::READ)?;
        let tree = history::Call(&mut ctx, h).tree();
        ops::close(ctx, h)?;
        let tree = tree?;
        let active = draft == view.over;
        if source.is_none() && !active && tree.head == tree.published {
            continue;
        }
        let name = if let Some(source) = source {
            ops::info(ctx, source)?.name.unwrap_or_default()
        } else if active && !ask.name.is_empty() {
            ask.name.rsplit('/').next().unwrap_or("[No Name]").into()
        } else {
            "[No Name]".into()
        };
        let mark = if active { "*" } else { "" };
        labels.push(format!("{mark}{name}"));
    }
    Ok(labels.join("  "))
}

fn owned(ctx: &dyn Calls, surface: &Surface, draft: Rd) -> Result<bool, Error> {
    let rd = match ops::lookup(ctx, draft, "owner") {
        Ok(rd) => rd,
        Err(Error::Invalid) => return Ok(false),
        Err(error) => return Err(error),
    };
    surface.watch(ctx, rd)?;
    Ok(decode::<Rd>(&ops::bytes(ctx, rd)?)? != NONE)
}
