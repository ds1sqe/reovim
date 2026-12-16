#![no_std]
#![forbid(unsafe_code)]
//! Experimental Git declarations, without a repository implementation.
//! Semantics, tags and bounds are owned by `modules/git/README.md`.

extern crate alloc;

use reovim_sdk::declare;

pub mod checkout;
pub mod index;

declare! {
    /// Read `/module/git/memory` for current and maximum reserved bytes.
    ///
    /// ```
    /// use reovim_git_api::git_memory::Memory;
    /// let memory = Memory { used: 1 << 20, limit: 64 << 20 };
    /// let bytes = reovim_sdk::encode(&memory);
    /// let read: Memory = reovim_sdk::decode(&bytes).unwrap();
    /// assert_eq!(read.limit - read.used, 63 << 20);
    /// ```
    #[allow(unused_imports, unused_variables)]
    api git_memory ver 1 {}
    record Memory { used: u64, limit: u64 }
}

declare! {
    /// `/module/git/open`: lease the repository enclosing an authorized
    /// directory Rd.
    api git_open ver 1 {
        0 open(root: Rd) -> Rd: WRITE;
    }
}

declare! {
    pub use super::result::Oid;

    /// `/module/git/<repo>`: start work and return its result Rd at once.
    /// File paths are relative to the opened directory. Analysis captures
    /// current Buffer bytes, never a saved file.
    api repository ver 1 {
        0 status() -> Rd: READ;
        1 diff(file: File) -> Rd: READ;
        2 blame(file: File) -> Rd: READ;
        3 hunks(file: File) -> Rd: READ;
        4 branches() -> Rd: READ;
        5 log(request: Log) -> Rd: READ;
        6 stage(hunk: Hunk) -> Rd: WRITE;
        7 reset(hunk: Hunk) -> Rd: WRITE;
        8 checkout(branch: [u8; 1024]) -> Rd: WRITE;
        9 show(commit: Oid) -> Rd: READ;
    }
    record File { path: [u8; 4096], buffer: Rd, expected: u64 }
    record Log { reference: [u8; 1024], path: [u8; 4096], limit: u32 }
    record Hunk { result: Rd, id: u64 }
}

declare! {
    /// A leased result: state is always readable; pages are Busy until
    /// ready. Page methods accept only the matching operation's result.
    api result ver 1 {
        0 state() -> State: READ;
        1 status(page: Page) -> Status: READ;
        2 diff(page: Bytes) -> Diff: READ;
        3 blame(page: Page) -> Blame: READ;
        4 hunks(page: Page) -> Hunks: READ;
        5 branches(page: Page) -> Branches: READ;
        6 log(page: Page) -> Commits: READ;
        7 blocked(page: Page) -> Paths: READ;
        8 show(page: Bytes) -> Diff: READ;
    }
    record State {
        kind: u8, ready: bool, error: utf8(32), detail: [u8; 4096],
        buffer: Rd, revision: u64, truncated: bool
    }
    record Page { first: u64, count: u32 }
    record Bytes { at: u64, len: u32 }
    record Oid { algorithm: u8, bytes: [u8; 32] }
    record Status { head: Head, total: u64, items: [Entry; 256] }
    record Head { reference: [u8; 1024], commit: Oid }
    record Entry {
        path: [u8; 4096], original: [u8; 4096],
        index: u8, worktree: u8
    }
    record Diff { total: u64, at: u64, bytes: [u8; 65536] }
    record Blame { total: u64, items: [Line; 256] }
    record Line {
        line: u64, original: u64, commit: Oid, path: [u8; 4096],
        author: [u8; 1024], time: i64, offset: i64, summary: [u8; 4096]
    }
    record Hunks { total: u64, items: [Hunk; 256] }
    record Hunk {
        id: u64, index_line: u64, index_lines: u64,
        buffer_line: u64, buffer_lines: u64,
        index_at: u64, index_len: u64, buffer_at: u64, buffer_len: u64
    }
    record Branches { head: Head, total: u64, items: [Branch; 256] }
    record Branch {
        reference: [u8; 1024], upstream: [u8; 1024],
        commit: Oid, current: bool, remote: bool
    }
    record Paths { total: u64, items: [[u8; 4096]; 256] }
    record Commits { total: u64, items: [Commit; 256] }
    record Commit {
        id: Oid, parents: [Oid; 64], author: [u8; 1024],
        time: i64, offset: i64, summary: [u8; 4096]
    }
}
