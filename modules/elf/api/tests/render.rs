//! Public host declarations stay reproducible.

#[test]
fn committed_rendering_matches() {
    assert_eq!(
        include_str!("../elf.elf.fipe"),
        reovim_elf_api::elf::text("elf"),
    );
}

#[test]
fn symbols_preserve_raw_names_and_extended_section_identity() {
    use reovim_elf_api::elf::{Symbol, Symbols};
    use reovim_sdk::{decode, encode};

    let symbols = Symbols {
        revision: 8,
        total: 2,
        items: vec![
            Symbol {
                index: 0,
                name: vec![b'x', 255],
                value: 0,
                size: 4,
                info: 0x12,
                other: 0x80,
                raw_section: 0xffff,
                section: 0xfff1,
            },
            Symbol {
                index: 1,
                name: vec![b'x', 255],
                value: u64::MAX,
                size: 0,
                info: 0x10,
                other: 0,
                raw_section: 0xfff1,
                section: 0xfff1,
            },
        ],
    };
    assert_eq!(decode::<Symbols>(&encode(&symbols)).unwrap(), symbols);
    assert_ne!(symbols.items[0].raw_section, symbols.items[1].raw_section);
}
