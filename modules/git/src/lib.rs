#![no_std]
#![forbid(unsafe_code)]
//! Leased Git status and captured-Buffer comparisons through granted jobs.

extern crate alloc;

#[cfg(test)]
extern crate std;

mod align;
mod job;
mod lines;
mod memory;
mod parse;
mod patch;
mod provider;
mod run;

use alloc::{
    collections::BTreeMap,
    rc::{Rc, Weak},
    vec::Vec,
};
use core::cell::{Cell, RefCell};
use reovim_git_api::{git_open, repository, result};
use reovim_kernel_interface::{Booted, Decl, Handle, Rd, process::Processes};
use reovim_sdk::progress::Progress;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Part {
    Open,
    Repository,
    Result,
    State,
    Progress,
}

#[derive(PartialEq, Eq)]
struct Scope {
    root: Vec<u8>,
    gitdir: Vec<u8>,
}

type Scopes = Rc<RefCell<BTreeMap<Vec<u8>, Weak<Scope>>>>;

struct Repository {
    root: Rd,
    cwd: Vec<u8>,
    ceiling: Vec<u8>,
    scope: Option<Rc<Scope>>,
    lease: Option<Handle>,
    readers: usize,
    results: usize,
}

struct Observed {
    repo: Rd,
    file: Option<(repository::File, Handle)>,
    readers: usize,
    children: [Rd; 2],
    state: result::State,
    progress: Progress,
    held: Option<memory::Held>,
    job: Option<job::Work>,
    selected: Option<job::Action>,
    input: Option<Handle>,
    answer: Option<job::Answer>,
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    made: u64,
    cookie: u64,
    nodes: BTreeMap<Rd, (Rd, Part)>,
    repos: BTreeMap<Rd, Repository>,
    results: BTreeMap<Rd, Observed>,
    handles: BTreeMap<u64, (Rd, bool)>,
}

struct Git {
    decls: [Decl; 3],
    state: RefCell<State>,
    process: Rc<dyn Processes>,
    index: Rc<dyn reovim_git_api::index::Transactions>,
    directory: reovim_fs_api::Directory,
    memory: Rc<Cell<usize>>,
    ceiling: Vec<u8>,
    scopes: Scopes,
}

/// The Git Module with no native grants; queries report Unsupported.
///
/// ```
/// assert!(!reovim_module_git::boot("").drivers.is_empty());
/// ```
#[must_use]
pub fn boot(_: &str) -> Booted {
    bound(
        Rc::new(reovim_kernel_interface::process::Unsupported),
        Rc::new(|_| Err(reovim_kernel_interface::Error::Unsupported)),
    )
}

/// Assemble Git with a separate process grant and the FS owner's resolver.
/// Neither service is obtained from a consumer's request or caller identity.
///
/// ```
/// # extern crate alloc;
/// let module = reovim_module_git::bound(
///     alloc::rc::Rc::new(reovim_kernel_interface::process::Unsupported),
///     alloc::rc::Rc::new(|_| Err(reovim_kernel_interface::Error::Denied)),
/// );
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn bound(
    process: Rc<dyn Processes>,
    directory: reovim_fs_api::Directory,
) -> Booted {
    writable(process, directory, Rc::new(reovim_git_api::index::Unsupported))
}

/// Assemble the same provider with separately granted index transactions.
///
/// See [`bound`] for read-only assembly. The adapter performs native work
/// away from the owner and preserves the index lock/publication contract.
#[must_use]
pub fn writable(
    process: Rc<dyn Processes>,
    directory: reovim_fs_api::Directory,
    index: Rc<dyn reovim_git_api::index::Transactions>,
) -> Booted {
    within(process, directory, index, Vec::new())
}

/// Assemble enclosing-repository discovery within an explicit native FS root.
///
/// The Process grant independently checks canonical containment. An empty
/// root retains exact-directory discovery for an empty/default composition.
#[must_use]
pub fn within(
    process: Rc<dyn Processes>,
    directory: reovim_fs_api::Directory,
    index: Rc<dyn reovim_git_api::index::Transactions>,
    root: Vec<u8>,
) -> Booted {
    let git = Rc::new(Git {
        decls: [git_open::decl(), repository::decl(), result::decl()],
        state: RefCell::default(),
        process,
        index,
        directory,
        memory: Rc::new(Cell::new(1 << 20)),
        ceiling: root,
        scopes: Rc::new(RefCell::new(BTreeMap::new())),
    });
    Booted { module: git.clone(), drivers: alloc::vec![git] }
}

#[cfg(test)]
mod align_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod patch_tests;

#[cfg(all(test, target_os = "linux"))]
mod oracle_tests;

#[cfg(all(test, target_os = "linux"))]
mod provider_tests;

#[cfg(all(test, target_os = "linux"))]
mod lifecycle_tests;

#[cfg(all(test, target_os = "linux"))]
mod fault_tests;

#[cfg(all(test, target_os = "linux"))]
mod status_tests;

#[cfg(all(test, target_os = "linux"))]
mod file_tests;

#[cfg(all(test, target_os = "linux"))]
mod repository_tests;

#[cfg(test)]
mod memory_tests;

#[cfg(all(test, target_os = "linux"))]
mod discovery_tests;
