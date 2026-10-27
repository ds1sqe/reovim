//! Public attribution keeps native identities and never saves Buffer edits.

use alloc::{string::ToString, vec, vec::Vec};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_sdk::ops;
use reovim_text_api::bytes;

use crate::{
    oracle_tests::Fixture,
    provider_tests::{buffer, complete, repository, suite},
    status_tests::commit,
};

fn blame(
    mut ctx: &dyn Calls,
    repo: Handle,
    file: repository::File,
) -> (Handle, Vec<result::Line>) {
    let rd = repository::Call(&mut ctx, repo).blame(file).unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let mut items = Vec::new();
    loop {
        let page = result::Call(&mut ctx, h)
            .blame(result::Page { first: items.len() as u64, count: 1 })
            .unwrap();
        if page.items.is_empty() {
            break;
        }
        items.extend(page.items);
    }
    (h, items)
}

fn native(fixture: &Fixture, path: &[u8], input: &[u8]) -> Vec<u8> {
    use std::{
        io::Write,
        os::unix::ffi::OsStrExt,
        process::{Command, Stdio},
    };
    let mut child = Command::new("git")
        .args(["blame", "--porcelain", "--contents", "-", "--"])
        .arg(std::ffi::OsStr::from_bytes(path))
        .current_dir(&fixture.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

fn same_native(lines: &[result::Line], native: &[u8]) {
    let headers: Vec<_> = native
        .split(|b| *b == b'\n')
        .filter(|row| {
            row.split(|b| *b == b' ').next().is_some_and(|id| {
                id.len() == 40 && id.iter().all(u8::is_ascii_hexdigit)
            })
        })
        .collect();
    assert_eq!(lines.len(), headers.len());
    for (line, header) in lines.iter().zip(headers) {
        let fields: Vec<_> = header.split(|b| *b == b' ').collect();
        if line.commit.algorithm == 0 {
            assert!(fields[0].iter().all(|&b| b == b'0'));
            assert_eq!((&*line.author, &*line.summary), (&b""[..], &b""[..]));
            assert_eq!(
                (line.original, line.time, line.offset),
                (line.line, 0, 0)
            );
            continue;
        }
        assert_eq!(crate::parse::oid(fields[0]).unwrap(), line.commit);
        assert_eq!(fields[1], (line.original + 1).to_string().as_bytes());
        assert_eq!(fields[2], (line.line + 1).to_string().as_bytes());
        assert!(
            native.windows(line.author.len() + 7).any(
                |row| row == [b"author ".as_slice(), &line.author].concat()
            )
        );
        assert!(
            native
                .windows(line.summary.len() + 8)
                .any(|row| row
                    == [b"summary ".as_slice(), &line.summary].concat())
        );
    }
}

#[test]
fn unsaved_first_last_and_boundary_match_native_and_pages_stay_immutable() {
    let (rig, fixture) = suite("git-blame-buffer");
    let old = b"first\nmiddle\nlast";
    std::fs::write(fixture.0.join("file"), old).unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    let file = repository::File { path: b"file".to_vec(), buffer, expected };
    let (h, lines) = blame(ctx, rh, file.clone());
    same_native(&lines, &native(&fixture, b"file", old));
    assert_eq!(lines.first().unwrap().original, 0);
    assert_eq!(lines.last().unwrap().original, 2);
    let changed = b"first\nunsaved\nlast";
    let revision = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit {
                at: 0,
                len: old.len() as u64,
                bytes: changed.to_vec(),
            }],
        })
        .unwrap();
    let stale = repository::Call(&mut ctx, rh).blame(file.clone()).unwrap();
    let sh = ctx.open(stale, Rights::READ).unwrap();
    assert_eq!(complete(ctx, sh).error, "Stale");
    let (next, changed_lines) =
        blame(ctx, rh, repository::File { expected: revision, ..file });
    same_native(&changed_lines, &native(&fixture, b"file", changed));
    assert_eq!(changed_lines[1].commit.algorithm, 0);
    assert_eq!(std::fs::read(fixture.0.join("file")).unwrap(), old);
    assert_eq!(
        result::Call(&mut ctx, h)
            .blame(result::Page { first: 0, count: 256 })
            .unwrap()
            .items,
        lines
    );
    assert_eq!(
        result::Call(&mut ctx, h).blame(result::Page { first: 4, count: 0 }),
        Err(Error::Invalid)
    );
    for handle in [h, next, sh, bh, rh] {
        ops::close(ctx, handle).unwrap();
    }
}

#[test]
fn staged_rename_keeps_historical_raw_path_and_head_attribution() {
    use std::os::unix::ffi::OsStrExt;
    let (rig, fixture) = suite("git-blame-rename");
    let old = b"old\t\xff";
    let raw = std::ffi::OsStr::from_bytes(old);
    std::fs::write(fixture.0.join(raw), b"first\nlast\n").unwrap();
    fixture.git(&[b"add", b"--", old]);
    commit(&fixture);
    fixture.git(&[b"mv", b"--", old, b"new"]);
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "new");
    let (h, lines) = blame(
        ctx,
        rh,
        repository::File { path: b"new".to_vec(), buffer, expected },
    );
    same_native(&lines, &native(&fixture, b"new", b"first\nlast\n"));
    assert!(lines.iter().all(|line| line.path == old));
    for handle in [h, bh, rh] {
        ops::close(ctx, handle).unwrap();
    }
}

#[test]
fn unborn_untracked_and_empty_files_have_absent_attribution() {
    let (rig, fixture) = suite("git-blame-unborn");
    std::fs::write(fixture.0.join("file"), b"one\ntwo").unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    let file = repository::File { path: b"file".to_vec(), buffer, expected };
    let (h, lines) = blame(ctx, rh, file.clone());
    assert!(lines.iter().all(|line| line.commit.algorithm == 0));
    assert_eq!(lines.iter().map(|line| line.line).collect::<Vec<_>>(), [0, 1]);
    std::fs::write(fixture.0.join("other"), b"committed\n").unwrap();
    fixture.git(&[b"add", b"other"]);
    commit(&fixture);
    let (untracked, after) = blame(ctx, rh, file.clone());
    assert_eq!(after, lines);
    let revision = bytes::Call(&mut ctx, bh)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit { at: 0, len: 7, bytes: vec![] }],
        })
        .unwrap();
    let (empty, lines) =
        blame(ctx, rh, repository::File { expected: revision, ..file });
    assert_eq!(lines, []);
    for handle in [h, untracked, empty, bh, rh] {
        ops::close(ctx, handle).unwrap();
    }
}

#[test]
fn index_only_edits_do_not_change_head_attribution_and_large_stdin_drains() {
    let (rig, fixture) = suite("git-blame-large-stdin");
    let mut content: Vec<u8> = (0..300)
        .flat_map(|line| alloc::format!("line {line}\n").into_bytes())
        .collect();
    content.extend(vec![b'x'; 1 << 20]);
    std::fs::write(fixture.0.join("file"), &content).unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let (buffer, bh, expected) = buffer(ctx, "file");
    std::fs::write(fixture.0.join("file"), b"index only\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    let rd = repository::Call(&mut ctx, rh)
        .blame(repository::File { path: b"file".to_vec(), buffer, expected })
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let mut lines = result::Call(&mut ctx, h)
        .blame(result::Page { first: 0, count: 256 })
        .unwrap()
        .items;
    lines.extend(
        result::Call(&mut ctx, h)
            .blame(result::Page { first: 256, count: 256 })
            .unwrap()
            .items,
    );
    same_native(&lines, &native(&fixture, b"file", &content));
    assert!(lines.iter().all(|line| line.commit.algorithm == 1));
    assert_eq!(lines.last().unwrap().line, 300);
    assert_eq!(std::fs::read(fixture.0.join("file")).unwrap(), b"index only\n");
    for handle in [h, bh, rh] {
        ops::close(ctx, handle).unwrap();
    }
}
