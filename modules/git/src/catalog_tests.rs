//! Branch, pinned history and commit display journeys through public Resources.

use alloc::{vec, vec::Vec};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_sdk::ops;
use std::{
    io::Write,
    process::{Command, Stdio},
};

use crate::{
    oracle_tests::Fixture,
    provider_tests::{complete, repository, suite},
    status_tests::commit,
};

fn branches(mut ctx: &dyn Calls, repo: Handle) -> result::Branches {
    let rd = repository::Call(&mut ctx, repo).branches().unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let page = result::Call(&mut ctx, h)
        .branches(result::Page { first: 0, count: 256 })
        .unwrap();
    ops::close(ctx, h).unwrap();
    page
}

fn history(fixture: &Fixture, count: usize) {
    let mut input = Vec::new();
    for n in 0..count {
        let message = alloc::format!("commit {n}\nsecond line\n\nbody\n");
        let file = alloc::format!("line {n}\n");
        input.extend(
            alloc::format!(
                concat!(
                    "commit refs/heads/main\n",
                    "author Author <author@example.org> {} +0530\n",
                    "committer Committer <commit@example.org> {} +0000\n",
                    "data {}\n{}M 100644 inline file\ndata {}\n{}\n"
                ),
                1_700_000_000 + n,
                1_700_000_000 + n,
                message.len(),
                message,
                file.len(),
                file,
            )
            .bytes(),
        );
    }
    let mut child = Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(&fixture.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    fixture.git(&[b"reset", b"--hard", b"HEAD"]);
}

#[test]
fn branches_match_native_refs_and_keep_unborn_detached_and_remote_identity() {
    let (rig, fixture) = suite("git-branches-native");
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let empty = branches(ctx, rh);
    assert_eq!(empty.head.reference, b"refs/heads/main");
    assert_eq!(empty.head.commit.algorithm, 0);
    assert_eq!(empty.items, []);
    history(&fixture, 2);
    fixture.git(&[b"branch", b"other"]);
    fixture.git(&[b"update-ref", b"refs/remotes/origin/main", b"HEAD"]);
    fixture.git(&[
        b"symbolic-ref",
        b"refs/remotes/origin/HEAD",
        b"refs/remotes/origin/main",
    ]);
    fixture.git(&[b"remote", b"add", b"origin", b"."]);
    fixture.git(&[b"branch", b"--set-upstream-to=origin/main", b"main"]);
    let page = branches(ctx, rh);
    let native = fixture.git(&[
        b"for-each-ref",
        b"--sort=refname",
        b"--format=%(refname)",
        b"refs/heads/",
        b"refs/remotes/",
    ]);
    let wanted: Vec<_> = native
        .split(|&b| b == b'\n')
        .filter(|row| !row.is_empty() && *row != b"refs/remotes/origin/HEAD")
        .map(<[u8]>::to_vec)
        .collect();
    assert_eq!(
        page.items.iter().map(|b| b.reference.clone()).collect::<Vec<_>>(),
        wanted
    );
    let main = page.items.iter().find(|b| b.current).unwrap();
    assert_eq!(main.reference, b"refs/heads/main");
    assert_eq!(main.upstream, b"refs/remotes/origin/main");
    assert_eq!(main.commit, page.head.commit);
    assert!(
        page.items
            .iter()
            .any(|b| b.remote && b.reference == b"refs/remotes/origin/main")
    );
    fixture.git(&[b"checkout", b"--detach", b"HEAD"]);
    let detached = branches(ctx, rh);
    assert_eq!(detached.head.reference, []);
    assert_eq!(detached.head.commit, page.head.commit);
    assert!(detached.items.iter().all(|b| !b.current));
    ops::close(ctx, rh).unwrap();
}

#[test]
fn log_pages_match_native_topology_and_remain_pinned_after_ref_movement() {
    let (rig, fixture) = suite("git-log-pages");
    history(&fixture, 300);
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let rd = repository::Call(&mut ctx, rh)
        .log(repository::Log { reference: vec![], path: vec![], limit: 300 })
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let first = result::Call(&mut ctx, h)
        .log(result::Page { first: 0, count: 256 })
        .unwrap();
    let native = fixture.git(&[
        b"rev-list",
        b"--topo-order",
        b"--max-count=300",
        b"HEAD",
    ]);
    let wanted: Vec<_> = native
        .split(|&b| b == b'\n')
        .filter(|b| !b.is_empty())
        .map(|b| crate::parse::oid(b).unwrap())
        .collect();
    fixture.git(&[b"update-ref", b"refs/heads/main", b"HEAD~100"]);
    let last = result::Call(&mut ctx, h)
        .log(result::Page { first: 256, count: 256 })
        .unwrap();
    assert_eq!(first.total, last.total);
    let items: Vec<_> = first.items.into_iter().chain(last.items).collect();
    assert_eq!(items.iter().map(|c| c.id.clone()).collect::<Vec<_>>(), wanted);
    assert_eq!(items.first().unwrap().summary, b"commit 299");
    assert_eq!(items.last().unwrap().summary, b"commit 0");
    assert_eq!(items.first().unwrap().author, b"Author");
    assert_eq!(items.first().unwrap().time, 1_700_000_299);
    assert_eq!(items.first().unwrap().offset, 330);
    for pair in items.windows(2) {
        assert_eq!(pair[0].parents, [pair[1].id.clone()]);
    }
    assert_eq!(items.last().unwrap().parents, []);
    assert_eq!(
        result::Call(&mut ctx, h).log(result::Page { first: 301, count: 0 }),
        Err(Error::Invalid)
    );
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn show_is_bounded_raw_stat_and_patch_on_a_read_only_result() {
    let (rig, fixture) = suite("git-show-native");
    std::fs::write(fixture.0.join("file"), b"before\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    std::fs::write(fixture.0.join("file"), b"after\n").unwrap();
    fixture.git(&[b"add", b"file"]);
    commit(&fixture);
    let id = fixture.git(&[b"rev-parse", b"HEAD"]);
    let oid = crate::parse::oid(id.strip_suffix(b"\n").unwrap()).unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let rd = repository::Call(&mut ctx, rh).show(oid).unwrap();
    assert_eq!(ctx.open(rd, Rights::WRITE), Err(Error::Denied));
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    assert!(ops::read(ctx, h, 0, 64).unwrap().starts_with(b"show ready\n"));
    let mut shown = Vec::new();
    loop {
        let page = result::Call(&mut ctx, h)
            .show(result::Bytes { at: shown.len() as u64, len: 17 })
            .unwrap();
        if page.bytes.is_empty() {
            break;
        }
        shown.extend(page.bytes);
    }
    let wanted = fixture.git(&[
        b"show",
        b"--stat",
        b"--patch",
        b"--no-ext-diff",
        b"--no-textconv",
        b"--no-show-signature",
        b"--no-color",
        b"--format=fuller",
        b"HEAD",
        b"--",
    ]);
    assert_eq!(shown, wanted);
    assert!(
        shown
            .windows(b"-before\n+after".len())
            .any(|bytes| bytes == b"-before\n+after")
    );
    assert_eq!(
        result::Call(&mut ctx, h).diff(result::Bytes { at: 0, len: 17 }),
        Err(Error::Invalid)
    );
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn merge_parent_order_and_topology_equal_native_log() {
    let (rig, fixture) = suite("git-log-merge");
    history(&fixture, 4);
    fixture.git(&[b"checkout", b"-b", b"side", b"HEAD~2"]);
    std::fs::write(fixture.0.join("side"), b"side\n").unwrap();
    fixture.git(&[b"add", b"side"]);
    commit(&fixture);
    fixture.git(&[b"checkout", b"main"]);
    fixture.git(&[
        b"-c",
        b"user.name=Fixture",
        b"-c",
        b"user.email=fixture@example.org",
        b"merge",
        b"--no-ff",
        b"-m",
        b"merge",
        b"side",
    ]);
    let native =
        fixture.git(&[b"rev-list", b"--topo-order", b"--parents", b"HEAD"]);
    let wanted: Vec<Vec<_>> = native
        .split(|&b| b == b'\n')
        .filter(|row| !row.is_empty())
        .map(|row| {
            row.split(|&b| b == b' ')
                .map(|id| crate::parse::oid(id).unwrap())
                .collect()
        })
        .collect();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let rd = repository::Call(&mut ctx, rh)
        .log(repository::Log {
            reference: b"refs/heads/main".to_vec(),
            path: vec![],
            limit: 100,
        })
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    let items = result::Call(&mut ctx, h)
        .log(result::Page { first: 0, count: 256 })
        .unwrap()
        .items;
    let actual: Vec<Vec<_>> = items
        .into_iter()
        .map(|c| core::iter::once(c.id).chain(c.parents).collect())
        .collect();
    assert_eq!(actual, wanted);
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn invalid_requests_refuse_and_unborn_log_is_a_successful_empty_snapshot() {
    let (rig, _fixture) = suite("git-log-unborn");
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    for limit in [0, 4097] {
        assert_eq!(
            repository::Call(&mut ctx, rh).log(repository::Log {
                reference: vec![],
                path: vec![],
                limit,
            }),
            Err(Error::Invalid)
        );
    }
    assert_eq!(
        repository::Call(&mut ctx, rh).log(repository::Log {
            reference: b"--all".to_vec(),
            path: vec![],
            limit: 10,
        }),
        Err(Error::Invalid)
    );
    let rd = repository::Call(&mut ctx, rh)
        .log(repository::Log { reference: vec![], path: vec![], limit: 10 })
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "");
    assert_eq!(
        result::Call(&mut ctx, h)
            .log(result::Page { first: 0, count: 256 })
            .unwrap()
            .items,
        []
    );
    let missing = repository::Call(&mut ctx, rh)
        .log(repository::Log {
            reference: b"refs/heads/missing".to_vec(),
            path: vec![],
            limit: 10,
        })
        .unwrap();
    let missing = ctx.open(missing, Rights::READ).unwrap();
    assert_eq!(complete(ctx, missing).error, "Stale");
    ops::close(ctx, missing).unwrap();
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn ten_thousand_commit_history_pins_while_pending_and_pages_without_retraversal()
 {
    use crate::provider_tests::{program, suite_with};
    use alloc::rc::Rc;
    use reovim_host::process::Service;
    use std::{
        os::unix::{ffi::OsStrExt, fs::PermissionsExt},
        time::{Duration, Instant},
    };
    let (rig, fixture) = suite_with("git-log-ten-thousand", |fixture| {
        let script = fixture.0.join("fixture-git");
        std::fs::write(
            &script,
            concat!(
                "#!/bin/sh\ncase \"$*\" in\n",
                "*rev-list*) printf started > rev-list-started;;\nesac\n",
                "exec /usr/bin/git \"$@\"\n",
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &script,
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        Rc::new(Service::new(
            "module.git",
            vec![program(fixture, script.as_os_str().as_bytes())],
            None,
        ))
    });
    history(&fixture, 10_000);
    let original = fixture.git(&[b"rev-parse", b"HEAD"]);
    let expected =
        crate::parse::oid(original.strip_suffix(b"\n").unwrap()).unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let preparation = Instant::now();
    let rd = repository::Call(&mut ctx, rh)
        .log(repository::Log { reference: vec![], path: vec![], limit: 4096 })
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut moved = false;
    let mut maximum = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let before = Instant::now();
        let state = result::Call(&mut ctx, h).state().unwrap();
        maximum = maximum.max(before.elapsed());
        if state.ready {
            assert_eq!(state.error, "");
            break;
        }
        if !moved && fixture.0.join("rev-list-started").exists() {
            fixture.git(&[b"update-ref", b"refs/heads/main", b"HEAD~10"]);
            moved = true;
        }
        assert!(Instant::now() < deadline, "bounded log did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    let total = preparation.elapsed();
    assert!(moved, "ref was moved while the result was pending");
    let before = Instant::now();
    let first = result::Call(&mut ctx, h)
        .log(result::Page { first: 0, count: 256 })
        .unwrap();
    let first_time = before.elapsed();
    let before = Instant::now();
    let late = result::Call(&mut ctx, h)
        .log(result::Page { first: 3840, count: 256 })
        .unwrap();
    let late_time = before.elapsed();
    assert_eq!(first.items.first().unwrap().id, expected);
    assert_eq!(late.items.last().unwrap().summary, b"commit 5904");
    std::println!(
        concat!(
            "catalog commits=10000 limit=4096 ",
            "prepare_ms={:.6} owner_max_ms={:.6} first_page_ms={:.6} ",
            "late_page_ms={:.6} ref_moved_while_pending={moved}"
        ),
        total.as_secs_f64() * 1000.0,
        maximum.as_secs_f64() * 1000.0,
        first_time.as_secs_f64() * 1000.0,
        late_time.as_secs_f64() * 1000.0,
        moved = moved,
    );
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}
