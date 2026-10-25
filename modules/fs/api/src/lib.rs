#![no_std]
#![forbid(unsafe_code)]
//! Filesystem operations declared independently of their native provider.

use reovim_sdk::declare;

declare! {
    /// Every directory: a new empty file or a new directory below it.
    /// A name already on disk is `Stale`, one the mirror does not
    /// accept is `Invalid`.
    api fs ver 1 {
        0 create(name: utf8(255)) -> Rd: WRITE;
        1 mkdir(name: utf8(255)) -> Rd: WRITE;
    }
}

declare! {
    /// Relative file paths, without registering a Resource per entry.
    /// Empty `from` begins a depth-first walk; return `next` unchanged to
    /// continue, until it is empty. The bounded token carries the last
    /// path and cumulative counters, with no retained server cursor.
    /// Missing continuation anchors are Stale. This is not an atomic
    /// filesystem snapshot. No ignore rules apply. Overflow refuses
    /// NoSpace: 65,536 visited entries including root, 16,384 files,
    /// 16 MiB candidate data,
    /// and 1,024 UTF-8 bytes per relative path. A page has at most 2,048
    /// paths. Only opening a selected path uses ordinary Resource lookup.
    api scan ver 1 {
        0 scan(args: Scan) -> Page: READ;
    }
    record Scan { root: Rd, from: utf8(4096) }
    record Page { paths: [utf8(1024); 2048], next: utf8(4096) }
}
