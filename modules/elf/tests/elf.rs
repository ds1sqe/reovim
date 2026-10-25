//! Numeric readelf oracles through public Buffer and view declarations.

use reovim_elf_api::{elf, source_view};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{bytes, history, open};
use std::collections::BTreeMap;

fn source(mut ctx: &dyn Calls, name: &str) -> Rd {
    let file =
        cell::resolve(ctx, ROOT, &format!("/module/fs/root/{name}")).unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let source = open::Call(&mut ctx, h).open(file).unwrap();
    ops::close(ctx, h).unwrap();
    source
}

fn view(mut ctx: &dyn Calls, source: Rd) -> Result<Rd, Error> {
    let opener = cell::resolve(ctx, ROOT, "/module/elf/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let view = source_view::Call(&mut ctx, h).open(source);
    ops::close(ctx, h).unwrap();
    view
}

fn number(value: &str) -> u64 {
    value.parse().unwrap()
}
fn small(value: &str) -> u32 {
    value.parse().unwrap()
}
fn octet(value: &str) -> u8 {
    value.parse().unwrap()
}
fn name(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks(2)
        .map(|b| {
            u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap()
        })
        .collect()
}

fn header(revision: u64, f: &[&str]) -> elf::Header {
    elf::Header {
        revision,
        source_length: number(f[1]),
        ident: name(f[2]),
        kind: small(f[3]),
        machine: small(f[4]),
        version: small(f[5]),
        entry: number(f[6]),
        program_at: number(f[7]),
        sections_at: number(f[8]),
        flags: small(f[9]),
        header_size: small(f[10]),
        program_size: small(f[11]),
        program_count: number(f[12]),
        section_size: small(f[13]),
        section_count: number(f[14]),
        names_section: number(f[15]),
    }
}

fn section(f: &[&str]) -> elf::Section {
    elf::Section {
        index: number(f[1]),
        name: name(f[2]),
        kind: small(f[3]),
        flags: number(f[4]),
        address: number(f[5]),
        at: number(f[6]),
        len: number(f[7]),
        link: small(f[8]),
        info: small(f[9]),
        alignment: number(f[10]),
        entry_size: number(f[11]),
    }
}

fn symbol(f: &[&str]) -> elf::Symbol {
    elf::Symbol {
        index: number(f[2]),
        name: name(f[3]),
        value: number(f[4]),
        size: number(f[5]),
        info: octet(f[6]),
        other: octet(f[7]),
        raw_section: small(f[8]),
        section: number(f[9]),
    }
}

fn compared(mut ctx: &dyn Calls, h: Handle, oracle: &str) {
    let actual = elf::Call(&mut ctx, h).header().unwrap();
    let mut lines =
        oracle.lines().map(|line| line.split('\t').collect::<Vec<_>>());
    let expected = header(actual.revision, &lines.next().unwrap());
    assert_eq!(actual, expected, "every normalized header field");
    let mut sections = Vec::new();
    let mut symbols: BTreeMap<u64, Vec<elf::Symbol>> = BTreeMap::new();
    for fields in lines {
        match fields[0] {
            "C" => sections.push(section(&fields)),
            "S" => symbols
                .entry(number(fields[1]))
                .or_default()
                .push(symbol(&fields)),
            _ => panic!("unknown oracle record"),
        }
    }
    let mut records = Vec::new();
    while (records.len() as u64) < actual.section_count {
        let page = elf::Call(&mut ctx, h)
            .sections(elf::Page {
                expected: actual.revision,
                first: records.len() as u64,
                count: 256,
            })
            .unwrap();
        assert_eq!(page.total, actual.section_count);
        records.extend(page.items);
    }
    assert_eq!(records, sections, "every section field, in source order");
    for (table, expected) in symbols {
        let mut records = Vec::new();
        while records.len() < expected.len() {
            let page = elf::Call(&mut ctx, h)
                .symbols(elf::SymbolPage {
                    expected: actual.revision,
                    table,
                    first: records.len() as u64,
                    count: 256,
                })
                .unwrap();
            assert_eq!(page.total, expected.len() as u64);
            records.extend(page.items);
        }
        assert_eq!(records, expected, "every symbol field for table{table}");
    }
}

#[test]
fn all_classes_and_endiannesses_match_readelf_field_for_field() {
    let rig = Rig::new("elf-readelf");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    let fixtures: [(&[u8], &str); 4] = [
        (
            include_bytes!("fixtures/i386.o"),
            include_str!("fixtures/i386.oracle"),
        ),
        (
            include_bytes!("fixtures/x86_64.o"),
            include_str!("fixtures/x86_64.oracle"),
        ),
        (
            include_bytes!("fixtures/powerpc.o"),
            include_str!("fixtures/powerpc.oracle"),
        ),
        (
            include_bytes!("fixtures/powerpc64.o"),
            include_str!("fixtures/powerpc64.oracle"),
        ),
    ];
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    for (index, (bytes, oracle)) in fixtures.into_iter().enumerate() {
        let name = format!("object{index}");
        rig.file(&name, bytes);
        let root = view(ctx, source(ctx, &name)).unwrap();
        let h = ctx.open(root, Rights::READ).unwrap();
        compared(ctx, h, oracle);
        let summary = ops::whole(ctx, h).unwrap();
        assert!(summary.windows(5).any(|s| s == b".text"));
        assert!(summary.windows(4).any(|s| s == b".bss"));
        ops::close(ctx, h).unwrap();
    }
}

#[test]
#[ignore = "requires REOVIM_ELF_BINARY and REOVIM_ELF_ORACLE"]
fn release_reovim_matches_readelf_field_for_field() {
    let binary = std::env::var("REOVIM_ELF_BINARY").unwrap();
    let oracle = std::env::var("REOVIM_ELF_ORACLE").unwrap();
    let rig = Rig::new("elf-release");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    rig.file("reovim", &std::fs::read(binary).unwrap());
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let root = view(ctx, source(ctx, "reovim")).unwrap();
    let h = ctx.open(root, Rights::READ).unwrap();
    compared(ctx, h, &std::fs::read_to_string(oracle).unwrap());
    let symbols = ops::lookup(ctx, root, "symbols").unwrap();
    let text = ops::bytes(ctx, symbols).unwrap();
    assert!(text.windows(4).any(|s| s == b"main"));
    ops::close(ctx, h).unwrap();
}

#[test]
fn leases_pages_stale_edits_and_cached_children_use_the_source() {
    let rig = Rig::new("elf-lifecycle");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    rig.file("object", include_bytes!("fixtures/x86_64.o"));
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = source(ctx, "object");
    let root = view(ctx, source).unwrap();
    let child = ops::lookup(ctx, root, "sections").unwrap();
    assert_eq!(ctx.open(child, Rights::READ), Err(Error::Gone));
    let h = ctx.open(root, Rights::READ).unwrap();
    let second = ctx.open(root, Rights::READ).unwrap();
    let held = ctx.open(child, Rights::READ).unwrap();
    assert_eq!(ctx.open(root, Rights::WRITE), Err(Error::Denied));
    assert_eq!(ctx.open(child, Rights::WRITE), Err(Error::Denied));
    let initial = elf::Call(&mut ctx, h).header().unwrap();
    let before = ops::whole(ctx, held).unwrap();
    assert!(before.windows(5).any(|s| s == b".text"));
    let page = elf::Page {
        expected: initial.revision,
        first: initial.section_count,
        count: 0,
    };
    assert_eq!(
        elf::Call(&mut ctx, h).sections(page.clone()).unwrap().items,
        [] as [elf::Section; 0]
    );
    assert_eq!(
        elf::Call(&mut ctx, h)
            .sections(elf::Page { first: page.first + 1, ..page }),
        Err(Error::Invalid)
    );
    assert_eq!(
        elf::Call(&mut ctx, h).sections(elf::Page { expected: 0, ..page }),
        Err(Error::Invalid)
    );
    assert_eq!(
        elf::Call(&mut ctx, h).sections(elf::Page { count: 257, ..page }),
        Err(Error::NoSpace)
    );
    assert_eq!(
        elf::Call(&mut ctx, h).symbols(elf::SymbolPage {
            expected: initial.revision,
            table: 2,
            first: 0,
            count: 1,
        }),
        Err(Error::Invalid)
    );
    let raw = ctx.open(source, Rights::READ | Rights::WRITE).unwrap();
    bytes::Call(&mut ctx, raw)
        .replace(bytes::Replace {
            expected: initial.revision,
            edits: vec![bytes::Edit {
                at: 48,
                len: 4,
                bytes: 0x8765_4321_u32.to_le_bytes().to_vec(),
            }],
        })
        .unwrap();
    assert_eq!(elf::Call(&mut ctx, h).sections(page), Err(Error::Stale));
    let header = ops::lookup(ctx, root, "header").unwrap();
    let text = ops::bytes(ctx, header).unwrap();
    assert!(String::from_utf8(text).unwrap().contains("flags=0x87654321"));
    let changed = elf::Call(&mut ctx, h).header().unwrap();
    assert_eq!(changed.flags, 0x8765_4321);
    history::Call(&mut ctx, raw).undo().unwrap();
    assert_eq!(elf::Call(&mut ctx, h).header().unwrap(), initial);
    assert_eq!(ops::whole(ctx, held).unwrap(), before);
    ops::close(ctx, raw).unwrap();
    ops::close(ctx, h).unwrap();
    assert_eq!(elf::Call(&mut ctx, second).header().unwrap(), initial);
    ops::close(ctx, second).unwrap();
    assert_eq!(ops::whole(ctx, held), Err(Error::Gone));
    ops::close(ctx, held).unwrap();
    assert_eq!(
        ops::bytes(ctx, source).unwrap(),
        include_bytes!("fixtures/x86_64.o")
    );
}

fn word(input: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(input[at..at + 8].try_into().unwrap())
}

fn put(input: &mut [u8], at: usize, value: u64, size: usize) {
    input[at..at + size].copy_from_slice(&value.to_le_bytes()[..size]);
}

fn table_offset(input: &[u8], index: usize) -> usize {
    usize::try_from(word(input, 40)).unwrap() + index * 64
}

#[test]
fn malformed_identification_headers_and_table_extents_are_typed_failures() {
    let original = include_bytes!("fixtures/x86_64.o");
    let rig = Rig::new("elf-invalid-header");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let mut cases = vec![
        (vec![], Error::Invalid),
        (b"not an elf at all".to_vec(), Error::Invalid),
        (original[..32].to_vec(), Error::Invalid),
    ];
    for (at, value, size, error) in [
        (4, 3, 1, Error::Unsupported),
        (5, 0, 1, Error::Unsupported),
        (6, 2, 1, Error::Unsupported),
        (20, 2, 4, Error::Unsupported),
        (40, u64::MAX - 1, 8, Error::Invalid),
        (58, 32, 2, Error::Invalid),
        (60, 65534, 2, Error::Invalid),
        (62, 8, 2, Error::Invalid),
        (52, 2, 2, Error::Invalid),
        (32, 600, 8, Error::Invalid),
    ] {
        let mut image = original.to_vec();
        put(&mut image, at, value, size);
        if at == 32 {
            put(&mut image, 56, 1, 2);
        }
        cases.push((image, error));
    }
    for (index, (image, expected)) in cases.into_iter().enumerate() {
        let name = format!("bad{index}");
        rig.file(&name, &image);
        assert_eq!(view(ctx, source(ctx, &name)), Err(expected), "{name}");
    }
}

#[test]
fn extended_counts_indices_raw_bits_and_name_bytes_are_preserved() {
    let mut image = include_bytes!("fixtures/x86_64.o").to_vec();
    let zero = table_offset(&image, 0);
    let strings = table_offset(&image, 1);
    let nobits = table_offset(&image, 4);
    let symbols = table_offset(&image, 5);
    let names = usize::try_from(word(&image, strings + 24)).unwrap();
    let symbols_at = usize::try_from(word(&image, symbols + 24)).unwrap();
    put(&mut image, 60, 0, 2);
    put(&mut image, 62, 65535, 2);
    put(&mut image, 56, 65535, 2);
    put(&mut image, zero + 32, 6, 8);
    put(&mut image, zero + 40, 1, 4);
    put(&mut image, zero + 44, 0, 4);
    image[names + 1] = 255;
    let indices_at = image.len() as u64;
    image.extend_from_slice(&[0; 16]);
    put(&mut image, nobits + 4, 18, 4);
    put(&mut image, nobits + 24, indices_at, 8);
    put(&mut image, nobits + 40, 5, 4);
    put(&mut image, nobits + 56, 4, 8);
    put(&mut image, symbols_at + 24 + 6, 65535, 2);
    put(&mut image, usize::try_from(indices_at).unwrap() + 4, 2, 4);
    image[symbols_at + 24 + 4] = 0xde;
    image[symbols_at + 24 + 5] = 0xa7;
    let rig = Rig::new("elf-extended");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    rig.file("object", &image);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let root = view(ctx, source(ctx, "object")).unwrap();
    let h = ctx.open(root, Rights::READ).unwrap();
    let header = elf::Call(&mut ctx, h).header().unwrap();
    assert_eq!(
        (header.section_count, header.names_section, header.program_count),
        (6, 1, 0)
    );
    let sections = elf::Call(&mut ctx, h)
        .sections(elf::Page { expected: header.revision, first: 2, count: 1 })
        .unwrap();
    assert_eq!(sections.items[0].name, b"\xfftext");
    let symbols = elf::Call(&mut ctx, h)
        .symbols(elf::SymbolPage {
            expected: header.revision,
            table: 5,
            first: 1,
            count: 1,
        })
        .unwrap();
    let symbol = &symbols.items[0];
    assert_eq!(symbol.name, b"example");
    assert_eq!((symbol.raw_section, symbol.section), (65535, 2));
    assert_eq!((symbol.info, symbol.other), (0xde, 0xa7));
    let text = String::from_utf8(ops::whole(ctx, h).unwrap()).unwrap();
    assert!(text.contains("\\xfftext"));
    ops::close(ctx, h).unwrap();
}

fn sections(
    mut ctx: &dyn Calls,
    h: Handle,
    count: u32,
) -> Result<elf::Sections, Error> {
    let header = elf::Call(&mut ctx, h).header()?;
    elf::Call(&mut ctx, h).sections(elf::Page {
        expected: header.revision,
        first: 0,
        count,
    })
}

#[test]
fn malformed_sections_symbols_and_strings_never_escape_source_ranges() {
    let original = include_bytes!("fixtures/x86_64.o");
    let rig = Rig::new("elf-invalid-records");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    for (index, (section, offset, value, size, symbol)) in [
        (2, 0, u32::MAX.into(), 4, false),
        (2, 24, u64::MAX, 8, false),
        (2, 48, 3, 8, false),
        (5, 40, 2, 4, true),
        (5, 56, 0, 8, true),
        (5, 32, 95, 8, true),
        (5, 40, 99, 4, false),
    ]
    .into_iter()
    .enumerate()
    {
        let mut image = original.to_vec();
        let at = table_offset(&image, section) + offset;
        put(&mut image, at, value, size);
        let name = format!("bad{index}");
        rig.file(&name, &image);
        let root = view(ctx, source(ctx, &name)).unwrap();
        let h = ctx.open(root, Rights::READ).unwrap();
        let head = elf::Call(&mut ctx, h).header().unwrap().revision;
        if symbol {
            assert_eq!(
                elf::Call(&mut ctx, h).symbols(elf::SymbolPage {
                    expected: head,
                    table: 5,
                    first: 0,
                    count: 2,
                }),
                Err(Error::Invalid)
            );
        } else {
            assert_eq!(sections(ctx, h, 256), Err(Error::Invalid));
        }
        ops::close(ctx, h).unwrap();
    }
    let mut image = original.to_vec();
    let nobits = table_offset(&image, 4);
    put(&mut image, nobits + 24, u64::MAX, 8);
    put(&mut image, nobits + 32, u64::MAX, 8);
    rig.file("nobits", &image);
    let root = view(ctx, source(ctx, "nobits")).unwrap();
    let h = ctx.open(root, Rights::READ).unwrap();
    let record = sections(ctx, h, 256).unwrap().items.remove(4);
    assert_eq!((record.at, record.len), (u64::MAX, u64::MAX));
    ops::close(ctx, h).unwrap();
}

fn large_names(length: usize) -> Vec<u8> {
    let mut image = include_bytes!("fixtures/x86_64.o").to_vec();
    let name_at = image.len() as u64;
    image.push(0);
    image.extend(std::iter::repeat_n(b'x', length));
    image.push(0);
    let headers = image.len() as u64;
    image.extend_from_slice(&[0; 64]);
    for index in 1..256 {
        let mut section = [0; 64];
        put(&mut section, 0, 1, 4);
        put(&mut section, 4, if index == 1 { 3 } else { 1 }, 4);
        put(&mut section, 24, name_at, 8);
        put(&mut section, 32, (length + 2) as u64, 8);
        image.extend_from_slice(&section);
    }
    put(&mut image, 40, headers, 8);
    put(&mut image, 60, 256, 2);
    put(&mut image, 62, 1, 2);
    image
}

#[test]
fn name_and_aggregate_limits_fail_without_clipping_and_smaller_pages_work() {
    let rig = Rig::new("elf-bounds");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    for size in [4096, 4097] {
        let name = format!("names{size}");
        rig.file(&name, &large_names(size));
        let root = view(ctx, source(ctx, &name)).unwrap();
        let h = ctx.open(root, Rights::READ).unwrap();
        if size == 4096 {
            let records = sections(ctx, h, 2).unwrap();
            assert_eq!(records.items[1].name, vec![b'x'; 4096]);
        } else {
            assert_eq!(sections(ctx, h, 2), Err(Error::NoSpace));
        }
        assert_eq!(sections(ctx, h, 256), Err(Error::NoSpace));
        ops::close(ctx, h).unwrap();
    }
}

#[test]
fn symbols_enforce_page_name_reference_and_aggregate_bounds() {
    let mut image = large_names(4096);
    let table = table_offset(&image, 2);
    let symbols_at = image.len() as u64;
    for _ in 0..256 {
        let mut symbol = [0; 24];
        put(&mut symbol, 0, 1, 4);
        image.extend_from_slice(&symbol);
    }
    put(&mut image, table + 4, 2, 4);
    put(&mut image, table + 24, symbols_at, 8);
    put(&mut image, table + 32, 256 * 24, 8);
    put(&mut image, table + 40, 1, 4);
    put(&mut image, table + 56, 24, 8);
    let rig = Rig::new("elf-symbol-bounds");
    rig.load("elf", reovim_module_elf::boot("")).unwrap();
    rig.file("symbols", &image);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let root = view(ctx, source(ctx, "symbols")).unwrap();
    let h = ctx.open(root, Rights::READ).unwrap();
    let expected = elf::Call(&mut ctx, h).header().unwrap().revision;
    let query = elf::SymbolPage { expected, table: 2, first: 0, count: 1 };
    let record =
        elf::Call(&mut ctx, h).symbols(query.clone()).unwrap().items.remove(0);
    assert_eq!(record.name, vec![b'x'; 4096]);
    for count in [256, 257] {
        assert_eq!(
            elf::Call(&mut ctx, h).symbols(elf::SymbolPage { count, ..query }),
            Err(Error::NoSpace)
        );
    }
    assert_eq!(
        elf::Call(&mut ctx, h).symbols(elf::SymbolPage { first: 257, ..query }),
        Err(Error::Invalid)
    );
    assert_eq!(
        elf::Call(&mut ctx, h)
            .symbols(elf::SymbolPage { first: 256, count: 0, ..query })
            .unwrap()
            .items,
        [] as [elf::Symbol; 0]
    );
    ops::close(ctx, h).unwrap();
    let original = include_bytes!("fixtures/x86_64.o");
    let strings = table_offset(original, 1);
    let start = usize::try_from(word(original, strings + 24)).unwrap();
    let len = usize::try_from(word(original, strings + 32)).unwrap();
    for (index, offset) in
        [start, start + len - 1, 72 + 24 + 6].into_iter().enumerate()
    {
        let mut image = original.to_vec();
        image[offset] = 99;
        let name = format!("invalid-name{index}");
        rig.file(&name, &image);
        let root = view(ctx, source(ctx, &name)).unwrap();
        let h = ctx.open(root, Rights::READ).unwrap();
        let expected = elf::Call(&mut ctx, h).header().unwrap().revision;
        assert_eq!(
            elf::Call(&mut ctx, h).symbols(elf::SymbolPage {
                expected,
                table: 5,
                first: 1,
                count: 1,
            }),
            Err(Error::Invalid)
        );
        ops::close(ctx, h).unwrap();
    }
}
