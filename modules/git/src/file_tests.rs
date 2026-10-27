//! File analysis uses Buffer heads and refuses unsupported index identities.

use alloc::{vec, vec::Vec};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Handle, Rights};
use reovim_sdk::ops;
use reovim_text_api::bytes;

use crate::{
    provider_tests::{buffer, complete, repository, suite},
    status_tests::commit,
};

fn analyze(
    mut ctx: &dyn Calls,
    repo: Handle,
    file: repository::File,
) -> result::State {
    let rd = repository::Call(&mut ctx, repo).diff(file).unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let state = complete(ctx, h);
    if !state.error.is_empty() {
        assert!(
            result::Call(&mut ctx, h)
                .diff(result::Bytes { at: 0, len: 1 })
                .is_err()
        );
    }
    ops::close(ctx, h).unwrap();
    state
}

#[test]
fn stale_binary_and_conversion_fail_without_saving() {
    let (rig, fixture) = suite("git-file-faults");
    std::fs::write(fixture.0.join("file"), b"old\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    let file = repository::File { path: b"file".to_vec(), buffer, expected };
    let revision = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit { at: 0, len: 4, bytes: b"a\0b".to_vec() }],
        })
        .unwrap();
    assert_eq!(analyze(ctx, rh, file.clone()).error, "Stale");
    let file = repository::File { expected: revision, ..file };
    assert_eq!(analyze(ctx, rh, file.clone()).error, "Binary");
    std::fs::write(fixture.0.join(".gitattributes"), b"file filter=fixture\n")
        .unwrap();
    assert_eq!(analyze(ctx, rh, file).error, "Unsupported");
    assert_eq!(std::fs::read(fixture.0.join("file")).unwrap(), b"old\n");
    ops::close(ctx, bh).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn untracked_and_intent_to_add_compare_with_an_empty_index() {
    let (rig, fixture) = suite("git-empty-index");
    std::fs::write(fixture.0.join("file"), b"new\n").unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    let file = repository::File { path: b"file".to_vec(), buffer, expected };
    let mut pages = Vec::new();
    for intent in [false, true] {
        if intent {
            fixture.git(&[b"add", b"-N", b"file"]);
        }
        let rd = repository::Call(&mut ctx, rh).hunks(file.clone()).unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        assert_eq!(complete(ctx, h).error, "");
        pages.push(
            result::Call(&mut ctx, h)
                .hunks(result::Page { first: 0, count: 256 })
                .unwrap(),
        );
        ops::close(ctx, h).unwrap();
    }
    assert_eq!(pages[0], pages[1]);
    let hunk = &pages[0].items[0];
    assert_eq!(
        (hunk.index_line, hunk.index_lines, hunk.index_at, hunk.index_len),
        (0, 0, 0, 0)
    );
    assert_eq!(
        (hunk.buffer_line, hunk.buffer_lines, hunk.buffer_at, hunk.buffer_len),
        (0, 1, 0, 4)
    );
    ops::close(ctx, bh).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn symlinks_and_unmerged_entries_refuse_file_analysis() {
    let (rig, fixture) = suite("git-index-kinds");
    std::fs::write(fixture.0.join("file"), b"base\n").unwrap();
    std::os::unix::fs::symlink("file", fixture.0.join("link")).unwrap();
    fixture.git(&[b"add", b"."]);
    commit(&fixture);
    let base = fixture.git(&[b"rev-parse", b"HEAD"]);
    fixture.git(&[b"checkout", b"-qb", b"side"]);
    std::fs::write(fixture.0.join("file"), b"side\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    fixture.git(&[b"checkout", b"-q", b"main"]);
    std::fs::write(fixture.0.join("file"), b"main\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    let file = repository::File { path: b"link".to_vec(), buffer, expected };
    assert_eq!(analyze(ctx, rh, file).error, "Unsupported");
    fixture.git(&[
        b"read-tree",
        b"-m",
        base.strip_suffix(b"\n").unwrap(),
        b"HEAD",
        b"side",
    ]);
    let file = repository::File { path: b"file".to_vec(), buffer, expected };
    assert_eq!(analyze(ctx, rh, file).error, "Unmerged");
    ops::close(ctx, bh).unwrap();
    ops::close(ctx, rh).unwrap();
}
