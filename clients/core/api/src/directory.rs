//! Directory listings for an editor window.
//!
//! ```
//! use reovim_client_api::{directory::Listing, NONE};
//! let listing = Listing { source: NONE, lines: 0, spans: Vec::new() };
//! assert!(listing.spans.is_empty());
//! ```

use reovim_sdk::declare;

/// Maximum number of styled byte ranges in one listing.
///
/// ```
/// assert_eq!(reovim_client_api::directory::MAX_SPANS, 4096);
/// ```
pub const MAX_SPANS: u32 = 4096;

declare! {
    use crate::window::Span;
    /// A directory provider opens a read-only snapshot, one entry per line.
    /// Row is zero based. Entry returns the exact Resource, including the
    /// parent for the first row when present. Parent returns NONE at root.
    /// Changed reports membership changes since open. The caller releases
    /// the source after its last draft view closes. Create takes one child
    /// name; a trailing slash requests a directory.
    /// A span covers a half-open byte range. Adjacent entries of one style
    /// share a span across their separating newlines. The limit is 4,096
    /// styled runs per listing. Unstyled entries separate runs.
    /// A style span paints text only. Line breaks inside it are unstyled,
    /// except that SELECTION and MATCH also paint the covered end cell.
    api directory ver 1 {
        0 list(directory: Rd) -> Listing: WRITE;
        1 entry(request: Row) -> Rd: READ;
        2 parent(source: Rd) -> Rd: READ;
        3 create(request: Create) -> Rd: WRITE;
        4 changed(source: Rd) -> bool: READ;
        5 release(source: Rd) -> (): WRITE;
        6 relist(request: Relist) -> Listing: WRITE;
        7 position(request: Find) -> u64: READ;
    }
    record Listing { source: Rd, lines: u64, spans: [Span; super::MAX_SPANS] }
    record Relist { source: Rd, directory: Rd }
    record Find { source: Rd, entry: Rd, fallback: u64 }
    record Row { source: Rd, row: u64 }
    record Create { source: Rd, name: utf8(256) }
}
pub use directory::*;
