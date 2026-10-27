//! Porcelain paths and index identities are bytes, not display strings.

use crate::parse::{self, Status};
use alloc::{format, vec, vec::Vec};
use reovim_kernel_interface::Error;

const OID: &str = "0123456789abcdef0123456789abcdef01234567";

fn headers(status: &mut Status, commit: &[u8], branch: &[u8]) {
    status.record(&[b"# branch.oid ", commit].concat()).unwrap();
    status.record(&[b"# branch.head ", branch].concat()).unwrap();
}

#[test]
fn status_preserves_raw_names_rename_order_and_conflict_columns() {
    let mut status = Status::new();
    headers(&mut status, OID.as_bytes(), b"main");
    status.record(b"? z\xff\n\t").unwrap();
    let ordinary = format!("1 .M N... 100644 100644 100644 {OID} {OID} ");
    status.record(&[ordinary.as_bytes(), b"space file"].concat()).unwrap();
    let rename = format!("2 R. N... 100644 100644 100644 {OID} {OID} R100 ");
    status.record(&[rename.as_bytes(), b"new\xff"].concat()).unwrap();
    status.record(b"old\xff\nname").unwrap();
    let unmerged = format!(
        "u UD N... 100644 100644 000000 100644 {OID} {OID} {OID} conflict"
    );
    status.record(unmerged.as_bytes()).unwrap();
    status.finish().unwrap();
    assert_eq!(status.head.reference, b"refs/heads/main");
    assert_eq!(status.head.commit, parse::oid(OID.as_bytes()).unwrap());
    let paths: Vec<_> = status.entries.keys().map(Vec::as_slice).collect();
    assert_eq!(
        paths,
        [b"conflict".as_slice(), b"new\xff", b"space file", b"z\xff\n\t"]
    );
    let renamed = &status.entries[b"new\xff".as_slice()];
    assert_eq!(renamed.original, b"old\xff\nname");
    assert_eq!((renamed.index, renamed.worktree), (b'R', b' '));
    let conflict = &status.entries[b"conflict".as_slice()];
    assert_eq!((conflict.index, conflict.worktree), (b'U', b'D'));
    let modified = &status.entries[b"space file".as_slice()];
    assert_eq!((modified.index, modified.worktree), (b' ', b'M'));
}

#[test]
fn status_distinguishes_unborn_detached_and_sha256() {
    let mut unborn = Status::new();
    headers(&mut unborn, b"(initial)", b"new");
    unborn.finish().unwrap();
    assert_eq!(unborn.head.reference, b"refs/heads/new");
    assert_eq!(unborn.head.commit, parse::absent());
    let mut detached = Status::new();
    let hex =
        b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    headers(&mut detached, hex, b"(detached)");
    detached.finish().unwrap();
    assert_eq!(detached.head.reference, []);
    assert_eq!(detached.head.commit.algorithm, 2);
    assert_eq!(
        detached.head.commit.bytes,
        [1, 35, 69, 103, 137, 171, 205, 239].repeat(4)
    );
}

#[test]
fn malformed_and_oversized_records_refuse_without_lossy_success() {
    let mut status = Status::new();
    assert_eq!(status.finish(), Err(Error::Invalid));
    headers(&mut status, b"(initial)", b"main");
    assert_eq!(status.record(b"? ../escape"), Err(Error::Invalid));
    assert_eq!(
        status.record(&[b"? ".as_slice(), &vec![b'x'; 4097]].concat()),
        Err(Error::NoSpace)
    );
    status.record(b"? same").unwrap();
    assert_eq!(status.record(b"? same"), Err(Error::Invalid));
    let rename = format!("2 R. N... 100644 100644 100644 {OID} {OID} R100 new");
    status.record(rename.as_bytes()).unwrap();
    assert_eq!(status.finish(), Err(Error::Invalid));
}

#[test]
fn index_keeps_stage_mode_and_exact_path() {
    let name = b"\xff space\nname";
    let row = [format!("100644 {OID} 0\t").as_bytes(), name].concat();
    let parsed = parse::index(&row, name).unwrap();
    assert_eq!(parsed.mode, 0o100_644);
    assert_eq!(parsed.stage, 0);
    assert_eq!(parsed.oid, parse::oid(OID.as_bytes()).unwrap());
    assert_eq!(parse::index(&row, b"another"), Err(Error::Invalid));
    let unmerged = format!("100755 {OID} 3\tfile");
    assert_eq!(parse::index(unmerged.as_bytes(), b"file").unwrap().stage, 3);
}

#[test]
fn relative_paths_refuse_traversal_but_keep_native_bytes() {
    for path in [b"".as_slice(), b"/a", b"a//b", b"a/./b", b"../b", b"a\0b"] {
        assert_eq!(parse::path(path), Err(Error::Invalid));
    }
    assert_eq!(parse::path(b"raw\xff space\n/name"), Ok(()));
}
