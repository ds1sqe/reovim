//! Public Kernel/SDK journeys over real binary Buffers.

use reovim_hex_api::{hex, source_view};
use reovim_kernel_interface::{Calls, Error, Handle, Op, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{bytes, history, open, publish, text, write_guard};

fn buffer(mut ctx: &dyn Calls, name: &str) -> Rd {
    let file =
        cell::resolve(ctx, ROOT, &format!("/module/fs/root/{name}")).unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/text/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let rd = open::Call(&mut ctx, h).open(file).unwrap();
    ops::close(ctx, h).unwrap();
    rd
}

fn mounted(mut ctx: &dyn Calls, source: Rd) -> (Rd, Handle) {
    let opener = cell::resolve(ctx, ROOT, "/module/hex/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let view = source_view::Call(&mut ctx, h).open(source).unwrap();
    ops::close(ctx, h).unwrap();
    (view, ctx.open(view, Rights::READ | Rights::WRITE).unwrap())
}

fn replace(
    mut ctx: &dyn Calls,
    h: Handle,
    at: u64,
    len: u64,
    value: &str,
) -> Result<(), Error> {
    text::Call(&mut ctx, h).replace(text::Edit { at, len, text: value.into() })
}

#[test]
fn nibbles_ascii_original_spans_undo_redo_and_saving_share_source() {
    let rig = Rig::new("hex-edit");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &[0, 255, 65, 46]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    let expected = format!(
        "00000000: 00ff 412e{}..A.{}\n",
        " ".repeat(32),
        " ".repeat(12)
    );
    assert_eq!(ops::whole(ctx, h).unwrap(), expected.as_bytes());
    replace(ctx, h, 10, 1, "A").unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [160, 255, 65, 46]);
    assert_eq!(&ops::whole(ctx, h).unwrap()[10..14], b"a0ff");
    replace(ctx, h, 13, 1, "0").unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [160, 240, 65, 46]);
    // Group two starts at column 15; its high nibble must stay high.
    replace(ctx, h, 15, 1, "5").unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [160, 240, 81, 46]);
    // The original identical-looking '.' span is a literal byte edit.
    replace(ctx, h, 51, 1, ".").unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [46, 240, 81, 46]);
    let before = history::Call(&mut ctx, h).tree().unwrap();
    let edits = vec![
        text::Edit { at: 12, len: 2, text: "41".into() },
        text::Edit { at: 52, len: 1, text: "Z".into() },
    ];
    text::Call(&mut ctx, h)
        .replace_many(text::Many { expected: before.head, edits })
        .unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [46, 90, 81, 46]);
    let after = history::Call(&mut ctx, h).tree().unwrap();
    assert_eq!(after.nodes.last().unwrap().parent, before.head);
    assert_eq!(after.head, before.head + 1);
    history::Call(&mut ctx, h).undo().unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [46, 240, 81, 46]);
    history::Call(&mut ctx, h).redo().unwrap();
    assert_eq!(ops::bytes(ctx, source).unwrap(), [46, 90, 81, 46]);
    publish::Call(&mut ctx, h).save().unwrap();
    assert_eq!(rig.disk("f"), [46, 90, 81, 46]);
    assert_eq!(
        history::Call(&mut ctx, h).tree().unwrap().published,
        after.head
    );
}

#[test]
fn a_read_handle_sees_the_source_revision_and_publication_through_hex() {
    let rig = Rig::new("hex-current");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &[0xff]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (view, h) = mounted(ctx, source);
    let reader = ctx.open(view, Rights::READ).unwrap();
    let write = ctx.open(view, Rights::WRITE).unwrap();
    replace(ctx, h, 10, 1, "a").unwrap();
    assert_eq!(history::Call(&mut ctx, write).current(), Err(Error::Denied));
    assert_eq!(
        history::Call(&mut ctx, reader).current().unwrap(),
        history::Current { head: 2, published: 1 }
    );
    publish::Call(&mut ctx, h).save().unwrap();
    history::Call(&mut ctx, h).undo().unwrap();
    assert_eq!(
        history::Call(&mut ctx, reader).current().unwrap(),
        history::Current { head: 1, published: 2 }
    );
    assert_eq!(rig.disk("f"), [0xaf]);
    ops::shut(ctx, &[reader, write, h]);
}

#[test]
fn every_invalid_edit_is_atomic_and_stale_edits_are_refused() {
    let rig = Rig::new("hex-invalid");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    let original: Vec<u8> = (0..17).collect();
    rig.file("f", &original);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    let before = history::Call(&mut ctx, h).tree().unwrap();
    for (at, len, value) in [
        (0, 1, "f"),
        (8, 1, "f"),
        (9, 1, "f"),
        (14, 1, "a"),
        (49, 1, "a"),
        (50, 1, "a"),
        (67, 1, "a"),
        (10, 0, "a"),
        (10, 1, ""),
        (10, 1, "λ"),
        (10, 1, "g"),
        (51, 1, "\t"),
        (80, 1, "f"),
        (120, 1, "A"),
        (13, 2, "aa"),
        (66, 3, "abc"),
        (u64::MAX, 1, "a"),
    ] {
        assert_eq!(
            replace(ctx, h, at, len, value),
            Err(Error::Invalid),
            "at={at}, len={len}, value={value:?}"
        );
        assert_eq!(ops::bytes(ctx, source).unwrap(), original);
        assert_eq!(history::Call(&mut ctx, h).tree().unwrap(), before);
    }
    let many = text::Many {
        expected: 1,
        edits: vec![
            text::Edit { at: 10, len: 1, text: "f".into() },
            text::Edit { at: 0, len: 1, text: "f".into() },
        ],
    };
    assert_eq!(text::Call(&mut ctx, h).replace_many(many), Err(Error::Invalid));
    assert_eq!(ops::bytes(ctx, source).unwrap(), original);
    replace(ctx, h, 10, 1, "a").unwrap();
    let stale = text::Many {
        expected: 1,
        edits: vec![text::Edit { at: 10, len: 1, text: "b".into() }],
    };
    assert_eq!(text::Call(&mut ctx, h).replace_many(stale), Err(Error::Stale));
    assert_eq!(ops::bytes(ctx, source).unwrap()[0], 0xa0);
}

#[test]
fn row_pages_track_source_revision_and_final_partial_bytes() {
    let rig = Rig::new("hex-pages");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &[255; 19]);
    rig.file("empty", &[]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    assert_eq!(
        hex::Call(&mut ctx, h).snapshot().unwrap(),
        hex::State { revision: 1, length: 19 }
    );
    let page = |expected, first, count| hex::Page { expected, first, count };
    let last = hex::Call(&mut ctx, h).rows(page(1, 1, 256)).unwrap();
    assert_eq!(last.items, [hex::Row { at: 16, bytes: vec![255; 3] }]);
    assert_eq!(last.length, 19);
    assert_eq!(last.revision, 1);
    assert_eq!(hex::Call(&mut ctx, h).rows(page(1, 2, 1)).unwrap().items, []);
    assert_eq!(hex::Call(&mut ctx, h).rows(page(1, 3, 1)), Err(Error::Invalid));
    assert_eq!(hex::Call(&mut ctx, h).rows(page(0, 0, 1)), Err(Error::Invalid));
    assert_eq!(
        hex::Call(&mut ctx, h).rows(page(1, 0, 257)),
        Err(Error::NoSpace)
    );
    let w = ctx.open(source, Rights::WRITE).unwrap();
    bytes::Call(&mut ctx, w)
        .replace(bytes::Replace {
            expected: 1,
            edits: vec![bytes::Edit { at: 16, len: 1, bytes: vec![65] }],
        })
        .unwrap();
    assert_eq!(hex::Call(&mut ctx, h).rows(page(1, 1, 1)), Err(Error::Stale));
    assert_eq!(&ops::whole(ctx, h).unwrap()[119..122], b"A..");
    let (_, empty) = mounted(ctx, buffer(ctx, "empty"));
    assert_eq!(ops::whole(ctx, empty).unwrap(), b"");
    assert_eq!(
        hex::Call(&mut ctx, empty).rows(page(1, 0, 1)).unwrap().items,
        []
    );
}

#[test]
fn last_root_reader_retires_view_but_source_and_other_views_survive() {
    let rig = Rig::new("hex-close");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &[0, 255]);
    let host = rig.host();
    let ctx = &host.own();
    let source = buffer(ctx, "f");
    let (view, h) = mounted(ctx, source);
    let second = ctx.open(view, Rights::READ).unwrap();
    let (other, other_h) = mounted(ctx, source);
    assert_ne!(view, other);
    ops::close(ctx, h).unwrap();
    replace(ctx, other_h, 10, 1, "a").unwrap();
    assert_eq!(&ops::whole(ctx, second).unwrap()[10..12], b"a0");
    ops::close(ctx, second).unwrap();
    assert!(ops::info(ctx, view).is_err());
    assert_eq!(ops::bytes(ctx, source).unwrap(), [160, 255]);
    assert_eq!(&ops::whole(ctx, other_h).unwrap()[10..12], b"a0");
    assert_eq!(
        ops::ready(ctx.submit(Op::Write {
            h: other_h,
            at: 10,
            bytes: b"ff".to_vec(),
        })),
        Err(Error::Unsupported)
    );
}

#[test]
fn bounded_readback_and_cached_prefix_follow_only_the_accepted_revision() {
    use reovim_text_api::readback;
    let rig = Rig::new("hex-cache");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    let mut original = vec![b'A'; 2 << 20];
    rig.file("f", &original);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    let before = ops::whole(ctx, h).unwrap();
    let last = (original.len() as u64 / 16 - 1) * 68;
    text::Call(&mut ctx, h)
        .replace_many(text::Many {
            expected: 1,
            edits: vec![
                text::Edit { at: 10, len: 1, text: "F".into() },
                text::Edit { at: last + 48, len: 1, text: "0".into() },
            ],
        })
        .unwrap();
    original[0] = 0xf1;
    *original.last_mut().unwrap() = 0x40;
    assert_eq!(ops::bytes(ctx, source).unwrap(), original);
    let changes = readback::Call(&mut ctx, h).changed(1).unwrap();
    assert_eq!(changes.revision, 2);
    assert_eq!(changes.length, before.len() as u64);
    assert_eq!(
        changes.edits.iter().map(|p| p.at).collect::<Vec<_>>(),
        [0, last]
    );
    assert!(changes.edits[0].text.starts_with("00000000: f141"));
    assert_eq!(&changes.edits[1].text.as_bytes()[47..49], b"40");
    assert_eq!(
        ops::read(ctx, h, 0, 68).unwrap(),
        changes.edits[0].text.as_bytes()
    );
    assert_eq!(
        ops::read(ctx, h, last, 68).unwrap(),
        changes.edits[1].text.as_bytes()
    );
    assert_eq!(readback::Call(&mut ctx, h).changed(0), Err(Error::Invalid));
    assert_eq!(readback::Call(&mut ctx, h).changed(2), Err(Error::Stale));
    let writer = ctx.open(source, Rights::WRITE).unwrap();
    bytes::Call(&mut ctx, writer)
        .replace(bytes::Replace {
            expected: 2,
            edits: vec![bytes::Edit { at: 16, len: 1, bytes: vec![b'Z'] }],
        })
        .unwrap();
    assert_eq!(readback::Call(&mut ctx, h).changed(1), Err(Error::Stale));
    assert_eq!(&ops::read(ctx, h, 68, 68).unwrap()[10..14], b"5a41");
}

#[test]
fn a_source_module_stays_live_until_the_projection_releases_it() {
    let rig = Rig::new("hex-source-lease");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &[0, 255]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (view, h) = mounted(ctx, source);
    assert_eq!(rig.unload("text"), Err(Error::Busy));
    assert_eq!(
        hex::Call(&mut ctx, h).snapshot().unwrap(),
        hex::State { revision: 1, length: 2 }
    );
    ops::close(ctx, h).unwrap();
    assert!(ops::info(ctx, view).is_err());
    rig.unload("text").unwrap();
    assert!(ops::info(ctx, source).is_err());
}

#[test]
fn fixed_row_pages_match_canonical_text_and_refuse_stale_requests() {
    use reovim_text_api::pages;
    let rig = Rig::new("hex-fixed-pages");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", &(0..33).collect::<Vec<u8>>());
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    let shape = pages::Call(&mut ctx, h).snapshot().unwrap();
    assert_eq!((shape.rows, shape.stride, shape.length), (3, 68, 204));
    let whole = String::from_utf8(ops::whole(ctx, h).unwrap()).unwrap();
    let page = pages::Call(&mut ctx, h)
        .read(pages::Page { expected: shape.generation, first: 1, count: 1 })
        .unwrap();
    assert_eq!(page.text, whole[68..136]);
    let last = pages::Call(&mut ctx, h)
        .read(pages::Page { expected: shape.generation, first: 2, count: 256 })
        .unwrap();
    assert_eq!(last.text, whole[136..]);
    for (first, count, expected, error) in [
        (0, 1, 0, Error::Invalid),
        (4, 1, shape.generation, Error::Invalid),
        (0, 257, shape.generation, Error::NoSpace),
    ] {
        assert_eq!(
            pages::Call(&mut ctx, h).read(pages::Page {
                expected,
                first,
                count,
            }),
            Err(error)
        );
    }
    replace(ctx, h, 10, 1, "a").unwrap();
    assert_eq!(
        pages::Call(&mut ctx, h).read(pages::Page {
            expected: shape.generation,
            first: 0,
            count: 1,
        }),
        Err(Error::Stale)
    );
}

#[test]
fn a_view_passes_the_guard_of_its_source_but_never_a_partial_write() {
    let rig = Rig::new("hex-guard");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", b"mine");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (view, h) = mounted(ctx, buffer(ctx, "f"));
    let apis = ops::info(ctx, view).unwrap().apis;
    assert!(apis.contains(&write_guard::hash()));
    rig.file("other", b"their bytes");
    std::fs::rename(rig.dir().join("other"), rig.dir().join("f")).unwrap();
    let mut guard = write_guard::Call(&mut ctx, h);
    assert_eq!(guard.start(0), Ok(Rd::NONE));
    let over = write_guard::Over { expected: 0, told: 0 };
    assert_eq!(guard.start_over(over), Ok(Rd::NONE));
    let rows = write_guard::Partial { told: 0, bytes: b"rows".into() };
    assert_eq!(guard.write_partial(rows), Err(Error::Unsupported));
    assert_eq!(rig.disk("f"), b"their bytes");
}

#[test]
fn an_edit_is_translated_without_being_made() {
    use reovim_text_api::translate;
    let rig = Rig::new("hex-translate");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    rig.file("f", b"one two\n");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let source = buffer(ctx, "f");
    let (_, h) = mounted(ctx, source);
    let edit = |at, text: &str| text::Edit {
        at,
        len: text.len() as u64,
        text: text.into(),
    };
    let mut asked = |expected, edits| {
        let change = text::Many { expected, edits };
        translate::Call(&mut ctx, h).source_edits(change)
    };
    // The first byte in both lanes, then the low digit of the third.
    let edits = vec![edit(51, "Z"), edit(10, "7"), edit(16, "1")];
    let made = |at, byte| bytes::Edit { at, len: 1, bytes: vec![byte] };
    let expected = vec![made(0, 0x7a), made(2, 0x61)];
    assert_eq!(asked(1, edits), Ok(expected));
    assert_eq!(asked(2, vec![edit(10, "7")]), Err(Error::Stale));
    assert_eq!(asked(1, vec![edit(10, "z")]), Err(Error::Invalid));
    assert_eq!(ops::bytes(ctx, source).unwrap(), b"one two\n");
}
