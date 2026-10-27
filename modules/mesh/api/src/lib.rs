#![no_std]
#![forbid(unsafe_code)]
//! Live-draft mesh declarations; ownership and format live in `../README.md`.
//!
//! ```
//! use reovim_mesh_api::mesh::Vertex;
//! let point = Vertex { x: 1.0, y: 2.0, z: 3.0 };
//! assert!(point.x < point.y && point.y < point.z);
//! ```

extern crate alloc;

use reovim_sdk::declare;

declare! {
    /// `/self/mesh/open`: derive a parsed view over a readable draft/2.
    /// Open returns an independent root; retain a READ root lease.
    /// Pump advances one bounded source capture or job poll/admission turn.
    /// No parse runs inline. Last root close retires its children and jobs.
    /// Capture is the owned mesh.parse input, not an editing operation.
    api mesh_open ver 1 {
        0 open(source: Rd) -> Rd: WRITE;
        1 pump(view: Rd) -> (): WRITE;
    }
    record Capture { source: Rd, generation: u64, bytes: [u8; 1 << 20] }
}

declare! {
    /// The parsed READ cell under a leased mesh root.
    /// Snapshot is a complete cached record, read once at 0 with 65,536
    /// bytes; a smaller buffer that cannot hold it is Invalid. Later offsets
    /// return EOF, never a tail from a different generation. Reads do no work.
    /// Observed is the current draft generation; accepted names the retained
    /// geometry. Valid means that geometry matches observed and parsing
    /// succeeded. Pending means capture or an owned parse is still needed.
    /// Invalid input retains last-valid geometry, with line/error explicit.
    /// Vertices are finite model coordinates within +/-1e6. Face indices are
    /// zero-based into this Snapshot, not stable across generations.
    api mesh ver 1 {}
    record Vertex { x: f64, y: f64, z: f64 }
    record Face { a: u32, b: u32, c: u32 }
    record Snapshot {
        source: Rd, observed: u64, accepted: u64,
        pending: bool, valid: bool, line: u64, error: utf8(512),
        vertices: [Vertex; 1024], faces: [Face; 2048]
    }
}
