//! Unified bytes and typed byte/line boundaries share the same edit path.

use crate::{
    align::Align,
    lines::Lines,
    memory::Held,
    patch::{self, Patch},
};
use alloc::{rc::Rc, vec::Vec};

fn patch(name: &[u8], old: &[u8], new: &[u8]) -> Patch {
    let mut held = Held::new(Rc::default()).unwrap();
    let mut a = Lines::new();
    let mut b = Lines::new();
    while !a.step(old, &mut 7, &mut held).unwrap() {}
    while !b.step(new, &mut 7, &mut held).unwrap() {}
    let mut align = Align::new();
    while !align.step((old, &a), (new, &b), &mut 7, &mut held).unwrap() {}
    let mut patch = Patch::new();
    while !patch
        .group(&align.edits, (old, &a), (new, &b), &mut 7, &mut held)
        .unwrap()
    {}
    while !patch.render(name, (old, &a), (new, &b), &mut 7, &mut held).unwrap()
    {
    }
    patch
}

#[test]
fn top_deletion_and_final_insertion_have_exact_spans_and_markers() {
    let old = b"top\nkeep\n";
    let new = b"keep\nlast";
    let patch = patch(b"space file", old, new);
    assert_eq!(
        patch.bytes,
        concat!(
            "diff --git a/space file b/space file\n",
            "--- a/space file\t\n+++ b/space file\t\n",
            "@@ -1 +0,0 @@\n-top\n",
            "@@ -2,0 +2 @@\n+last\n\\ No newline at end of file\n",
        )
        .as_bytes()
    );
    let first = &patch.hunks[0];
    assert_eq!((first.index_line, first.index_lines), (0, 1));
    assert_eq!((first.buffer_line, first.buffer_lines), (0, 0));
    assert_eq!((first.index_at, first.index_len), (0, 4));
    assert_eq!((first.buffer_at, first.buffer_len), (0, 0));
    let second = &patch.hunks[1];
    assert_ne!(first.id, 0);
    assert_ne!(first.id, second.id);
    assert_eq!((second.index_line, second.index_lines), (2, 0));
    assert_eq!((second.buffer_line, second.buffer_lines), (1, 1));
    assert_eq!((second.index_at, second.index_len), (old.len() as u64, 0));
    assert_eq!((second.buffer_at, second.buffer_len), (5, 4));
}

#[test]
fn adjacent_changes_form_one_hunk_and_raw_payload_is_preserved() {
    let patch = patch(b"raw\xff\n", b"a\xff\nold", b"b\xfe\nnew");
    let expected = [
        concat!(
            "diff --git \"a/raw\\377\\n\" \"b/raw\\377\\n\"\n",
            "--- \"a/raw\\377\\n\"\n+++ \"b/raw\\377\\n\"\n",
            "@@ -1,2 +1,2 @@\n",
        )
        .as_bytes(),
        b"-a\xff\n-old\n\\ No newline at end of file\n",
        b"+b\xfe\n+new\n\\ No newline at end of file\n",
    ]
    .concat();
    assert_eq!(patch.bytes, expected);
    assert_eq!(patch.hunks[0].index_len, 6);
    assert_eq!(patch.hunks[0].buffer_len, 6);
    assert!(patch.hunks.get(1).is_none());
}

#[test]
fn empty_and_equal_inputs_have_no_patch_or_hunks() {
    for bytes in [b"".as_slice(), b"same\n", b"unterminated"] {
        let patch = patch(b"file", bytes, bytes);
        assert_eq!(patch.bytes, []);
        assert_eq!(patch.hunks, []);
    }
}

#[test]
fn git_path_quotes_controls_and_complete_native_bytes() {
    assert_eq!(patch::quoted(b"a/", b"space file"), b"a/space file");
    assert_eq!(
        patch::quoted(b"b/", b"\x07\x08\t\n\x0b\x0c\r\"\\\xff"),
        b"\"b/\\a\\b\\t\\n\\v\\f\\r\\\"\\\\\\377\"",
    );
    let _: Vec<u8> = patch::quoted(b"a/", b"file");
}
