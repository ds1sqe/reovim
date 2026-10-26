//! Window-owned closed folds, separate from looks and Buffer contents.
//!
//! The editing owner supplies this READ resource through
//! [`crate::chrome::regions::Context::folds`]. NONE means unsupported.
//! See `clients/core/api/folds.md` for projection and retention rules.
//!
//! ```
//! use reovim_client_api::folds::{Closed, Revision};
//! use reovim_kernel_interface::Rd;
//! let revision = Revision { over: Rd(20), head: 7, generation: 3 };
//! let fold = Closed { from: 0, to: 12, line: 0, lines: 2 };
//! assert_eq!(revision.over, Rd(20));
//! assert!(fold.lines >= 2);
//! ```

use reovim_sdk::declare;

declare! {
    /// A window's editing owner serves its retained closed intervals.
    /// `revision` bootstraps the current Buffer/head/fold-generation fence.
    /// Head is History's current head, or the draft's content generation
    /// without History. Fold generation advances on closed-state changes
    /// and text reconciliation, including undo that reuses a History head.
    /// Reads perform no parsing, edits, I/O or background execution.
    /// Revision remains available during cooperative preparation. Against
    /// its current fence candidates may be Busy; old fences are Stale.
    /// Closed may answer empty before candidates settle only when the
    /// owner can prove every row open. Otherwise closed is Busy too;
    /// partial or previous-head intervals are never substituted.
    ///
    /// `closed` requires all three revision fields to match, otherwise
    /// Stale. From/to are a half-open UTF-8 Buffer byte viewport; reversed,
    /// out-of-bounds or non-boundary ranges are Invalid. Results include
    /// whole closed folds intersecting the viewport, including headers
    /// above it. An empty viewport includes folds covering that byte.
    ///
    /// Closed.from/to are whole-line half-open byte boundaries, including
    /// a final newline when present. Line is the zero-based header line;
    /// lines counts the covered source lines, at least two. Single-line
    /// and duplicate candidates are removed. Nesting is kept; intervals
    /// never cross. Results sort by from ascending, then to descending.
    /// More than 4096 results returns NoSpace, never a truncated answer.
    /// `candidates` uses the same fence and viewport, returning open and
    /// closed folds. Fold.level is the positive source nesting level;
    /// closed is this window's retained state, including hidden children.
    /// The owner prepares candidates outside reads and emits Modify when
    /// revision or presentation changes.
    ///
    /// ```ignore
    /// use client.folds
    /// revision_at = path => folds.revision (folds.at path)
    /// ```
    api folds ver 1 {
        0 revision() -> Revision: READ;
        1 closed(args: Query) -> [Closed; 4096]: READ;
        2 candidates(args: Query) -> [Fold; 4096]: READ;
    }
    record Revision { over: Rd, head: u64, generation: u64 }
    record Query {
        over: Rd, head: u64, generation: u64, from: u64, to: u64
    }
    record Fold { range: Closed, level: u64, closed: bool }
    record Closed { from: u64, to: u64, line: u64, lines: u64 }
}

pub use folds::*;
