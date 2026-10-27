#![no_std]
#![forbid(unsafe_code)]
//! Leased live-draft geometry, parsed by composition-bound owned jobs.
//!
//! ```
//! let module = reovim_module_mesh::boot("");
//! assert!(!module.drivers.is_empty());
//! ```
extern crate alloc;

mod parse;
mod provider;
mod view;

use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use core::cell::RefCell;
use reovim_kernel_interface::{Booted, Decl, Error, Rd};
use reovim_mesh_api::{mesh, mesh_open};
use reovim_sdk::{decode, encode};

#[derive(Clone, Copy)]
enum Part {
    Root,
    Source,
    Parsed,
}

struct Owned {
    readers: u64,
    parsed: Rd,
    bytes: Vec<u8>,
    view: Option<view::View>,
}

#[derive(Default)]
struct State {
    home: Option<Rd>,
    entry: Option<Rd>,
    next: u64,
    cookie: u64,
    roots: BTreeMap<Rd, Owned>,
    nodes: BTreeMap<Rd, (Rd, Part)>,
    handles: BTreeMap<u64, (Rd, bool)>,
}

struct Mesh {
    decls: [Decl; 2],
    state: RefCell<State>,
}

/// Assemble the portable Module; hosted work comes from client.jobs.
///
/// ```
/// assert!(!reovim_module_mesh::boot("").drivers.is_empty());
/// ```
#[must_use]
pub fn boot(_: &str) -> Booted {
    let module = Rc::new(Mesh {
        decls: [mesh_open::decl(), mesh::decl()],
        state: RefCell::default(),
    });
    Booted { module: module.clone(), drivers: alloc::vec![module] }
}

/// Pure mesh.parse producer: owned Capture bytes to Snapshot bytes.
///
/// ```
/// use reovim_mesh_api::mesh_open::Capture;
/// let input = Capture { source: reovim_kernel_interface::Rd(42),
///     generation: 1, bytes: b"v 1 2 3\n".to_vec() };
/// let output = reovim_module_mesh::produce(reovim_sdk::encode(&input))?;
/// let model: reovim_mesh_api::mesh::Snapshot = reovim_sdk::decode(&output)?;
/// assert!(model.valid);
/// # Ok::<(), reovim_kernel_interface::Error>(())
/// ```
///
/// # Errors
/// Invalid for malformed Capture wire input; parse errors are Snapshot data.
pub fn produce(input: Vec<u8>) -> Result<Vec<u8>, Error> {
    use reovim_sdk::Typed as _;
    if !reovim_kernel_interface::value::fits(&input, &mesh_open::Capture::ty())
    {
        return Err(Error::Invalid);
    }
    let capture: mesh_open::Capture = decode(&input)?;
    drop(input);
    if capture.generation == 0 {
        return Err(Error::Invalid);
    }
    Ok(encode(&parse::parse(&capture)))
}
