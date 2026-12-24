#![no_std]
#![forbid(unsafe_code)]
//! Versioned Buffer diagnostics, independent of any language producer.
//!
//! Composition loads [`Diagnostics::booted`] at `/self/diagnostics` and
//! calls [`Diagnostics::tick`] off drawing. Checks run through the
//! Client's typed host-job service; reads never execute analysis.

extern crate alloc;

mod input;
mod publication;
mod resource;
mod schedule;
mod text;

use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};
use core::cell::{OnceCell, RefCell};

use reovim_client_api::{analysis, diagnostics::Snapshot};
use reovim_kernel_interface::{Booted, Error, Handle, Rd};

/// One composition-selected checker and the file names it analyses.
///
/// ```
/// let producer = reovim_plugin_diagnostics::Producer {
///     name: "fipe", suffix: ".fipe", options: "/self/fipe/interfaces",
///     snapshots: &[],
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
    /// Other read-only Snapshot producers selected by composition.
    pub snapshots: &'static [SnapshotSource],
}

/// A Snapshot producer served at `root/N/diagnostics` for Buffer `N`.
///
/// ```
/// let source = reovim_plugin_diagnostics::SnapshotSource {
///     name: "fipe.run", root: "/self/notebook",
/// };
/// assert_eq!(source.name, "fipe.run");
/// ```
#[derive(Clone, Copy)]
pub struct SnapshotSource {
    /// Producer label required on every contributed record.
    pub name: &'static str,
    /// Resource root containing per-Buffer diagnostics resources.
    pub root: &'static str,
}

struct Installed {
    snapshot: Snapshot,
    options_version: u64,
    text: String,
    paths: Vec<String>,
    keys: Vec<Option<(Rd, u64)>>,
}

struct Publication {
    snapshot: Snapshot,
    rendered: String,
    inputs: Vec<(Rd, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    Check,
    Snapshot,
}

#[derive(PartialEq, Eq)]
struct Failure {
    kind: FailureKind,
    error: Error,
    report: String,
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
    published: Option<Publication>,
    unpublished: bool,
    failure: Option<Failure>,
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
    /// Drafts no producer checks, with the source that says so. It is not
    /// asked for its path on every turn.
    others: RefCell<BTreeMap<Rd, Rd>>,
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
            others: RefCell::default(),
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
