#![no_std]
#![forbid(unsafe_code)]
//! Git presentation over committed server Buffer revisions.
//!
//! Composition services bounded query steps between input turns.
//! Looks and commands only read retained state or admit actions; they
//! never wait for Git, save a file, or silently flush a draft.

extern crate alloc;

mod admission;
mod blame;
mod browse;
mod marks;
mod preview;
mod resource;
mod schedule;

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::cell::{Cell, OnceCell, RefCell};
use reovim_client_region::messages::Stream;
use reovim_git_api::result::Hunk;
use reovim_kernel_interface::{Booted, Error, Handle, Rd};

struct Query {
    rd: Rd,
    handle: Handle,
    revision: u64,
    hunks: Vec<Hunk>,
    first: u64,
    total: Option<u64>,
    lines: Vec<u64>,
    at: u64,
    length: Option<u64>,
}

struct Action {
    handle: Handle,
    reset: bool,
    generation: u64,
    revision: u64,
}

#[derive(Clone, Copy)]
struct Binding {
    draft: Rd,
    node: Rd,
    looks: Rd,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Visibility {
    Hidden,
    Returning,
    Shown,
}

struct Served {
    node: Rd,
    looks: Rd,
    draft: Rd,
    buffer: Rd,
    path: Vec<u8>,
    repo: (Rd, Handle),
    revision: u64,
    shown: u64,
    visibility: Visibility,
    due: u64,
    query: Option<Query>,
    installed: Option<Query>,
    action: Option<Action>,
    preview: Option<preview::Preview>,
    blame: Option<blame::Blame>,
    failure: Option<String>,
    reason: Option<String>,
    not_repository: bool,
}

/// Bounded Git presentation service, loaded at `/self/git`.
pub struct Git {
    home: OnceCell<Rd>,
    served: RefCell<Vec<Served>>,
    waiting: RefCell<BTreeMap<Rd, (Binding, Option<Error>)>>,
    show_order: Cell<u64>,
    turn: Cell<usize>,
    return_turn: Cell<usize>,
    messages: Stream,
    browse: RefCell<Option<browse::Browse>>,
    displays: RefCell<Vec<browse::Display>>,
}

impl Git {
    /// Construct an uninstalled service; composition owns its servicing.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            home: OnceCell::new(),
            served: RefCell::new(Vec::new()),
            waiting: RefCell::default(),
            show_order: Cell::new(0),
            turn: Cell::new(0),
            return_turn: Cell::new(0),
            messages: Stream::default(),
            browse: RefCell::new(None),
            displays: RefCell::new(Vec::new()),
        })
    }

    /// Module/Driver pair to load before servicing or discovery.
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: alloc::vec![self.clone()] }
    }
}
