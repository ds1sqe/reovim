#![no_std]
#![forbid(unsafe_code)]
//! The api the search Module publishes, for it and for whoever calls
//! it: the bytes both sides hash are these declarations', and the
//! byte shape of one `matches` entry, which is fixed and carries no
//! framing of its own.

extern crate alloc;

use alloc::vec::Vec;

use reovim_sdk::declare;

declare! {
    /// Search a readable source, or a directory advertising fs.scan/1.
    /// The returned view contains matches and progress. Directory work is
    /// inert until a root READ holder drives matches; last root close
    /// cancels. Directory `from` is ignored; files follow scan DFS order.
    ///
    /// Seek reuses the view and matches identity, replacing progress with
    /// a fresh identity for this query. Resolve progress again after each
    /// successful seek. Invalid patterns preserve the last valid query.
    /// Buffer progress advertises SDK progress/1 (byte units); directory
    /// progress advertises directory_progress/1 (file units and outcomes).
    /// Select the progress record by its advertised declaration.
    ///
    /// Matches are byte coordinates over source identities. At the held
    /// frontier, Busy means more work, empty bytes mean EOF, and errors
    /// preserve previously held rows. At most 65,536 rows are retained;
    /// overflow is explicit NoSpace. Reads of held rows/progress do no work.
    api search ver 1 {
        0 open(args: Open) -> Rd: WRITE;
        1 seek(args: Seek) -> (): WRITE;
    }
    record Open {
        source: Rd,
        pattern: utf8(1024),
        ignorecase: bool,
        smartcase: bool,
        from: u64,
    }
    record Seek {
        view: Rd,
        pattern: utf8(1024),
        ignorecase: bool,
        smartcase: bool,
        from: u64,
    }
    record Match {
        over: Rd,
        at: u64,
        len: u64,
    }
}

/// The bytes of one [`search::Match`]: `over`, `at` and `len`, each a
/// `u64`, one after the other with no framing between them.
pub const ENTRY: usize = 24;

/// The most a single line may cost the fill, its own `\n` counted.
///
/// Past it a window is not cut mid-line, which would fake `^` and `$`
/// at the cut, so it fails `NoSpace` for good instead.
/// `reovim_module_search`'s fill.rs turns this into a count of chunks.
pub const LINE: u64 = 1 << 20;

/// The whole entries `bytes` holds, dropping a trailing partial one: a
/// read of `matches` always ends on an entry's own bound, but a
/// caller stitching together reads of its own might not.
#[must_use]
pub fn entries(bytes: &[u8]) -> Vec<search::Match> {
    let (whole, _) = bytes.as_chunks::<ENTRY>();
    whole.iter().filter_map(|one| reovim_sdk::decode(one).ok()).collect()
}

// Buffer progress is sdk::progress/1. Containers advertise this declaration
// instead; consumers select by Info.apis, never by the byte length.
declare! {
    /// File counts for a directory query; total is zero until the final scan
    /// page. Matched counts result rows, skipped/failed count finished files.
    #[allow(clippy::module_inception, unused_imports, unused_variables)]
    api directory_progress ver 1 {}
    record Progress {
        done: u64, total: u64, matched: u64, skipped: u64, failed: u64
    }
}

declare! {
    /// Directory view details. Each finished skipped/failed file has one
    /// outcome, in scan order. `next` is zero at the current retained end;
    /// more outcomes may arrive until matches reaches EOF or a terminal
    /// error. Unknown source identities (lookup failure) use Rd(0).
    api directory ver 1 {
        0 outcomes(first: u64) -> Outcomes: READ;
    }
    record Outcome {
        path: utf8(1024), over: Rd, reason: u8, error: utf8(32)
    }
    record Outcomes { items: [Outcome; 256], next: u64 }
}

/// A NUL in the first 8 KiB skips a directory file.
pub const BINARY: u8 = 1;
/// Invalid UTF-8 skips the whole file, including any matches held privately.
pub const NON_UTF8: u8 = 2;
/// A failed file; `error` is the closed Kernel Error variant name.
pub const FAILED: u8 = 3;
/// Retained result rows per view. Overflow is `NoSpace`, preserving prior rows.
pub const MATCHES: usize = 65_536;
/// Retained detailed outcomes per directory view (the scan file bound).
pub const OUTCOMES: usize = 16_384;
