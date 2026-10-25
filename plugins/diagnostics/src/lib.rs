#![no_std]
#![forbid(unsafe_code)]
//! Versioned Buffer diagnostics, independent of any language producer.
//!
//! Composition loads [`Diagnostics::booted`] at `/self/diagnostics` and
//! calls [`Diagnostics::tick`] off drawing. Producers run through the
//! Client's typed host-job service; reads never execute analysis.

extern crate alloc;

mod input;
mod resource;
mod schedule;
mod text;

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::cell::{OnceCell, RefCell};

use reovim_client_api::{analysis, diagnostics::Snapshot};
use reovim_kernel_interface::{Booted, Error, Handle, Rd};

/// One composition-selected producer and the file names it analyses.
///
/// ```
/// let producer = reovim_plugin_diagnostics::Producer {
///     name: "fipe", suffix: ".fipe", options: "/self/fipe/interfaces",
/// };
/// ```
#[derive(Clone, Copy)]
pub struct Producer {
    /// Name registered with the Client's owned-work backend.
    pub name: &'static str,
    /// A source filename suffix, including its dot.
    pub suffix: &'static str,
    /// Resource containing this producer's explicit configuration text.
    pub options: &'static str,
}

struct Installed {
    snapshot: Snapshot,
    options_version: u64,
    text: String,
    rendered: String,
    paths: Vec<String>,
    keys: Vec<Option<(Rd, u64)>>,
}

struct Active {
    generation: u64,
    options_version: u64,
    input: analysis::Input,
    handle: Handle,
    rounds: u8,
}

struct Served {
    node: Rd,
    looks: Rd,
    draft: Rd,
    path: String,
    producer: Producer,
    generation: u64,
    options_version: u64,
    observed: Vec<Option<(Rd, u64)>>,
    options: String,
    due: u64,
    pending: bool,
    active: Option<Active>,
    installed: Option<Installed>,
    failure: Option<(Error, String)>,
    files: BTreeMap<String, analysis::File>,
    previous: String,
    previous_files: Vec<analysis::File>,
}

/// One generic diagnostics service, with no live interpreter state.
///
/// ```
/// let service = reovim_plugin_diagnostics::Diagnostics::new(Vec::new());
/// let _module = service.booted();
/// ```
pub struct Diagnostics {
    producers: Vec<Producer>,
    home: OnceCell<Rd>,
    served: RefCell<Vec<Served>>,
}

impl Diagnostics {
    /// Construct an uninstalled service for the selected producers.
    ///
    /// See the type's example.
    #[must_use]
    pub fn new(producers: Vec<Producer>) -> Rc<Self> {
        Rc::new(Self {
            producers,
            home: OnceCell::new(),
            served: RefCell::new(Vec::new()),
        })
    }

    /// Its Module and single Driver, ready to load at `/self/diagnostics`.
    ///
    /// See the type's example.
    #[must_use]
    pub fn booted(self: &Rc<Self>) -> Booted {
        Booted { module: self.clone(), drivers: alloc::vec![self.clone()] }
    }
}
