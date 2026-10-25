#![no_std]
#![forbid(unsafe_code)]
//! Hex view declarations. The projection contract is in
//! `modules/hex/README.md`.

extern crate alloc;

use reovim_sdk::declare;
pub use reovim_text_api::source_view;

declare! {
    /// Bounded source rows, without synthesized text or EOF padding.
    /// `expected` is the nonzero source History revision, not a view counter.
    api hex ver 1 {
        0 snapshot() -> State: READ;
        1 rows(page: Page) -> Rows: READ;
    }
    record State { revision: u64, length: u64 }
    record Page { expected: u64, first: u64, count: u32 }
    record Rows { revision: u64, length: u64, items: [Row; 256] }
    record Row { at: u64, bytes: [u8; 16] }
}
