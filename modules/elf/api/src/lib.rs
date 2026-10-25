#![no_std]
#![forbid(unsafe_code)]
//! Read-only ELF declarations; semantics are owned by `modules/elf/README.md`.

extern crate alloc;

use reovim_sdk::declare;
pub use reovim_text_api::source_view;

declare! {
    /// Integer fields are normalized across ELF32/ELF64 and both byte orders.
    /// Raw identity, names, types and flags remain lossless.
    api elf ver 1 {
        0 header() -> Header: READ;
        1 sections(page: Page) -> Sections: READ;
        2 symbols(page: SymbolPage) -> Symbols: READ;
    }
    record Header {
        revision: u64, source_length: u64, ident: [u8; 16],
        kind: u32, machine: u32, version: u32, entry: u64,
        program_at: u64, sections_at: u64, flags: u32,
        header_size: u32, program_size: u32, program_count: u64,
        section_size: u32, section_count: u64, names_section: u64
    }
    record Page { expected: u64, first: u64, count: u32 }
    record Sections { revision: u64, total: u64, items: [Section; 256] }
    record Section {
        index: u64, name: [u8; 4096], kind: u32, flags: u64,
        address: u64, at: u64, len: u64, link: u32, info: u32,
        alignment: u64, entry_size: u64
    }
    record SymbolPage {
        expected: u64, table: u64, first: u64, count: u32
    }
    record Symbols { revision: u64, total: u64, items: [Symbol; 256] }
    record Symbol {
        index: u64, name: [u8; 4096], value: u64, size: u64,
        info: u8, other: u8, raw_section: u32, section: u64
    }
}
