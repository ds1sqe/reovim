#![no_std]
#![forbid(unsafe_code)]
//! A read-only, leased ELF view over a byte Buffer.
//!
//! ```
//! let module = reovim_module_elf::boot("");
//! assert!(!module.drivers.is_empty());
//! ```

extern crate alloc;

mod header;
mod input;
mod sections;
mod symbols;

mod presentation;
mod provider;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;
use reovim_elf_api::{elf, source_view};
use reovim_kernel_interface::{Booted, Decl, Handle, Rd};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Part {
    Root,
    Source,
    Header,
    Sections,
    Symbols,
}

struct View {
    source: Rd,
    held: Option<Handle>,
    readers: usize,
    cursor: u64,
    texts: BTreeMap<Rd, (u64, Rc<Vec<u8>>)>,
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    opener: Option<Rd>,
    made: u64,
    cookie: u64,
    views: BTreeMap<Rd, View>,
    nodes: BTreeMap<Rd, (Rd, Part)>,
    handles: BTreeMap<u64, (Rd, bool)>,
}

struct Elf {
    decls: [Decl; 2],
    state: RefCell<State>,
}

/// The ELF Module, ready to load at `/module/elf`.
///
/// ```
/// let module = reovim_module_elf::boot("");
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn boot(_: &str) -> Booted {
    let driver = Rc::new(Elf {
        decls: [source_view::decl(), elf::decl()],
        state: RefCell::default(),
    });
    Booted { module: driver.clone(), drivers: alloc::vec![driver] }
}
