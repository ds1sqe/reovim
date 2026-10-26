mod pinned;

use super::{ACTIVE, Fixture, Ordering, git};
use crate::git::transaction::Checkout;
use reovim_git_api::checkout::{
    Report, Request, Status, Transaction, Transactions,
};
use std::{
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    process::Command,
    time::{Duration, Instant},
};

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    git(&fixture.root, &["config", "user.name", "Fixture"]);
    git(&fixture.root, &["config", "user.email", "fixture@example.org"]);
    git(&fixture.root, &["commit", "-qm", "before"]);
    git(&fixture.root, &["checkout", "-qb", "other"]);
    std::fs::write(fixture.root.join("file"), b"after\n").unwrap();
    git(&fixture.root, &["add", "file"]);
    git(&fixture.root, &["commit", "-qm", "after"]);
    git(&fixture.root, &["checkout", "-q", "main"]);
    fixture
}

fn adapter(fixture: &Fixture) -> Checkout {
    let index = fixture.index();
    Checkout { root: index.root, program: index.program, wake: None }
}

fn request(fixture: &Fixture, branch: &str) -> Request {
    let oid = git(&fixture.root, &["rev-parse", branch]);
    Request {
        cwd: fixture.root.as_os_str().as_bytes().to_vec(),
        reference: branch.as_bytes().to_vec(),
        expected: oid.strip_suffix(b"\n").unwrap().to_vec(),
    }
}

fn prepared(transaction: &mut dyn Transaction) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = transaction.poll();
        if state == Status::Prepared {
            return;
        }
        assert_eq!(state, Status::Pending);
        assert!(Instant::now() < deadline, "checkout preparation stuck");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn finish(transaction: &mut dyn Transaction) -> Report {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Status::Finished(report) = transaction.poll() {
            return report;
        }
        assert!(Instant::now() < deadline, "checkout completion stuck");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn retired() {
    let deadline = Instant::now() + Duration::from_secs(20);
    while ACTIVE.load(Ordering::Acquire) != 0 {
        assert!(Instant::now() < deadline, "checkout worker survived");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn local_checkout_attaches_and_remote_checkout_detaches_without_forcing() {
    let fixture = fixture();
    let mut transaction =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    assert_eq!(finish(&mut *transaction).error, "");
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/other\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"after\n");
    git(&fixture.root, &["update-ref", "refs/remotes/origin/main", "main"]);
    let mut remote = adapter(&fixture)
        .begin(request(&fixture, "refs/remotes/origin/main"))
        .unwrap();
    prepared(&mut *remote);
    remote.commit().unwrap();
    assert_eq!(finish(&mut *remote).error, "");
    let detached = Command::new("git")
        .current_dir(&fixture.root)
        .args(["symbolic-ref", "-q", "HEAD"])
        .output()
        .unwrap();
    assert!(!detached.status.success());
    assert_eq!(
        git(&fixture.root, &["rev-parse", "HEAD"]),
        git(&fixture.root, &["rev-parse", "main"])
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"old\n");
}

#[test]
fn dirty_refusal_keeps_git_stderr_head_index_and_worktree_unchanged() {
    let fixture = fixture();
    std::fs::write(fixture.root.join("file"), b"unsaved disk\n").unwrap();
    let native = Command::new("git")
        .current_dir(&fixture.root)
        .args(["checkout", "other"])
        .output()
        .unwrap();
    assert!(!native.status.success());
    let mut transaction =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    let report = finish(&mut *transaction);
    assert_eq!(report.error, "WouldOverwrite");
    assert_eq!(report.detail, native.stderr);
    assert_eq!(report.blocked, Some(vec![b"file".to_vec()]));
    assert!(!report.truncated);
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
    assert_eq!(
        std::fs::read(fixture.root.join("file")).unwrap(),
        b"unsaved disk\n"
    );
}

#[test]
fn cancellation_before_acceptance_and_changed_tip_never_start_checkout() {
    let fixture = fixture();
    let mut cancelled =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *cancelled);
    drop(cancelled);
    retired();
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    let mut stale =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *stale);
    git(&fixture.root, &["update-ref", "refs/heads/other", "main"]);
    stale.commit().unwrap();
    assert_eq!(finish(&mut *stale).error, "Stale");
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"old\n");
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
}

fn wrapper(fixture: &Fixture, body: &str) -> Checkout {
    let script = fixture.root.join("fixture-git");
    std::fs::write(
        &script,
        format!(
            concat!(
                "#!/bin/sh\ncase \"$*\" in\n*checkout*)\n{}\n;;\nesac\n",
                "exec /usr/bin/git \"$@\"\n"
            ),
            body
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .unwrap();
    let mut adapter = adapter(fixture);
    adapter.program.executable = script.as_os_str().as_bytes().to_vec();
    adapter
}

#[test]
fn accepted_checkout_survives_close_and_reports_real_branch_completion() {
    let fixture = fixture();
    let adapter = wrapper(
        &fixture,
        concat!(
            "printf started > .checkout-started\n",
            "while [ ! -f .checkout-release ]; do /bin/sleep 0.01; done\n",
            "/usr/bin/git \"$@\"\ncode=$?\n",
            "printf '%s' \"$code\" > .checkout-finished\nexit \"$code\"",
        ),
    );
    let mut transaction =
        adapter.begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fixture.root.join(".checkout-started").exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(transaction);
    std::fs::write(fixture.root.join(".checkout-release"), b"release").unwrap();
    retired();
    assert_eq!(
        std::fs::read(fixture.root.join(".checkout-finished")).unwrap(),
        b"0"
    );
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/other\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"after\n");
}

#[test]
fn overflow_keeps_draining_and_checkout_completes_with_an_explicit_prefix() {
    use reovim_git_api::repository;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::ops;
    let fixture = fixture();
    let checkout = wrapper(
        &fixture,
        concat!(
            "i=0\nwhile [ $i -lt 70000 ]; do\n",
            "printf x\nprintf y >&2\ni=$((i+1))\ndone",
        ),
    );
    let (_rig, host, repo) = mounted(&fixture, checkout);
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    let rd = repository::Call(&mut ctx, repo)
        .checkout(b"refs/heads/other".to_vec())
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let state = public_finish(ctx, h);
    assert_eq!(state.error, "");
    assert!(state.truncated);
    assert_eq!(state.detail, vec![b'y'; 4096]);
    let wanted = [
        b"checkout ready\noutput prefix (truncated)\n".as_slice(),
        &vec![b'x'; 65536],
    ]
    .concat();
    assert_eq!(ops::whole(ctx, h).unwrap(), wanted);
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/other\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"after\n");
    ops::close(ctx, h).unwrap();
    ops::close(ctx, repo).unwrap();
}

#[test]
fn a_prepared_stage_holds_the_native_lock_and_checkout_refuses_busy() {
    use reovim_git_api::index::{Status as IndexStatus, Transactions as _};
    let fixture = fixture();
    let mut stage = fixture.index().begin(fixture.request()).unwrap();
    assert_eq!(super::settled(&mut *stage), IndexStatus::Prepared);
    let mut transaction =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    assert_eq!(finish(&mut *transaction).error, "Busy");
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    stage.commit().unwrap();
    super::committed(&mut *stage);
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"staged\n");
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"old\n");
}

fn mounted(
    fixture: &Fixture,
    checkout: Checkout,
) -> (
    reovim_rig::Rig,
    std::rc::Rc<reovim_client::Host>,
    reovim_kernel_interface::Handle,
) {
    use reovim_git_api::index;
    use reovim_host::process::Service;
    use std::rc::Rc;
    let rig = reovim_rig::Rig::new("checkout-public");
    rig.unload("fs").unwrap();
    let (fs, directory) =
        reovim_module_fs::bound(fixture.root.to_str().unwrap());
    rig.load("fs", fs).unwrap();
    let mut program = fixture.index().program;
    program.override_keys.push(b"GIT_CEILING_DIRECTORIES".to_vec());
    let process = Rc::new(Service::new("git", vec![program], None));
    rig.load(
        "git",
        reovim_module_git::within(
            process,
            directory,
            Rc::new(index::Unsupported),
            Rc::new(checkout),
            fixture.root.as_os_str().as_bytes().to_vec(),
        ),
    )
    .unwrap();
    let host = rig.utilities();
    reovim_client::dev::boot(
        &host,
        Box::new(|_| None),
        reovim_client::Clip::none(),
        "",
        None,
        None,
        "",
    )
    .unwrap();
    let repo = repository(&host);
    (rig, host, repo)
}

fn repository(host: &reovim_client::Host) -> reovim_kernel_interface::Handle {
    use reovim_git_api::git_open;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::{cell, ops, walk::ROOT};
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    let root = cell::resolve(ctx, ROOT, "/module/fs/root").unwrap();
    let opener = cell::resolve(ctx, ROOT, "/module/git/open").unwrap();
    let h = ctx.open(opener, Rights::WRITE).unwrap();
    let repo = git_open::Call(&mut ctx, h).open(root).unwrap();
    ops::close(ctx, h).unwrap();
    ctx.open(repo, Rights::READ | Rights::WRITE).unwrap()
}

fn public_finish(
    mut ctx: &dyn reovim_kernel_interface::Calls,
    h: reovim_kernel_interface::Handle,
) -> reovim_git_api::result::State {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = reovim_git_api::result::Call(&mut ctx, h).state().unwrap();
        if state.ready {
            return state;
        }
        assert!(Instant::now() < deadline, "public checkout did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn public_checkout_then_source_refresh_keeps_a_dirty_client_draft() {
    use reovim_client_api::{buffers, draft};
    use reovim_git_api::repository;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_module_text::text;
    use reovim_sdk::{cell, decode, ops, walk::ROOT};
    let fixture = fixture();
    let (_rig, host, repo) = mounted(&fixture, adapter(&fixture));
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    let source = cell::resolve(ctx, ROOT, "/module/fs/root/file").unwrap();
    let list = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let h = ctx.open(list, Rights::WRITE).unwrap();
    let buffer = buffers::Call(&mut ctx, h).open(source).unwrap();
    ops::close(ctx, h).unwrap();
    let buffer_h = ctx.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    text::Call(&mut ctx, buffer_h)
        .replace(text::Edit { at: 0, len: 0, text: "typed ".into() })
        .unwrap();
    let rd = repository::Call(&mut ctx, repo)
        .checkout(b"refs/heads/other".to_vec())
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let state = public_finish(ctx, h);
    assert_eq!((state.kind, state.error.as_str()), (9, ""));
    assert_eq!(ops::bytes(ctx, buffer).unwrap(), b"typed old\n");
    let expected = draft::Call(&mut ctx, buffer_h).generation().unwrap();
    let refresh = draft::Call(&mut ctx, buffer_h).refresh(expected).unwrap();
    let held = ctx.open(refresh, Rights::READ).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status: draft::Refresh =
            decode(&ops::read(ctx, held, 0, 128).unwrap()).unwrap();
        if status.done {
            assert!(status.external);
            break;
        }
        assert!(Instant::now() < deadline);
    }
    assert_eq!(ops::bytes(ctx, buffer).unwrap(), b"typed old\n");
    assert_eq!(
        draft::Call(&mut ctx, buffer_h).sync(),
        Err(reovim_kernel_interface::Error::Stale)
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"after\n");
    for h in [held, h, buffer_h, repo] {
        ops::close(ctx, h).unwrap();
    }
}

#[test]
fn ambiguous_native_paths_keep_verbatim_refusal_and_public_blocked_is_unsupported()
 {
    use reovim_git_api::{repository, result};
    use reovim_kernel_interface::{Calls, Error, Rights};
    use reovim_sdk::ops;
    let fixture = fixture();
    for name in ["a", "b", "a\n\tb"] {
        std::fs::write(fixture.root.join(name), b"base\n").unwrap();
    }
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "names"]);
    git(&fixture.root, &["checkout", "-qb", "ambiguous"]);
    std::fs::write(fixture.root.join("a\n\tb"), b"target\n").unwrap();
    git(&fixture.root, &["add", "."]);
    git(&fixture.root, &["commit", "-qm", "target"]);
    git(&fixture.root, &["checkout", "-q", "main"]);
    for name in ["a", "b", "a\n\tb"] {
        std::fs::write(fixture.root.join(name), b"dirty\n").unwrap();
    }
    let native = Command::new("git")
        .current_dir(&fixture.root)
        .args(["checkout", "ambiguous"])
        .output()
        .unwrap();
    assert!(!native.status.success());
    let (_rig, host, repo) = mounted(&fixture, adapter(&fixture));
    let own = host.own();
    let mut ctx = &own as &dyn Calls;
    let rd = repository::Call(&mut ctx, repo)
        .checkout(b"refs/heads/ambiguous".to_vec())
        .unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let state = public_finish(ctx, h);
    assert_eq!(state.error, "WouldOverwrite");
    assert_eq!(state.detail, native.stderr);
    assert_eq!(
        result::Call(&mut ctx, h)
            .blocked(result::Page { first: 0, count: 256 }),
        Err(Error::Unsupported)
    );
    for name in ["a", "b", "a\n\tb"] {
        assert_eq!(std::fs::read(fixture.root.join(name)).unwrap(), b"dirty\n");
    }
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    ops::close(ctx, h).unwrap();
    ops::close(ctx, repo).unwrap();
}

#[test]
fn a_branch_named_like_force_is_data_and_cannot_discard_dirty_files() {
    let fixture = fixture();
    git(&fixture.root, &["update-ref", "refs/heads/--force", "other"]);
    std::fs::write(fixture.root.join("file"), b"dirty\n").unwrap();
    let mut transaction = adapter(&fixture)
        .begin(request(&fixture, "refs/heads/--force"))
        .unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    assert_eq!(finish(&mut *transaction).error, "WouldOverwrite");
    assert_eq!(
        git(&fixture.root, &["symbolic-ref", "HEAD"]),
        b"refs/heads/main\n"
    );
    assert_eq!(std::fs::read(fixture.root.join("file")).unwrap(), b"dirty\n");
    assert_eq!(git(&fixture.root, &["show", ":file"]), b"old\n");
}

#[test]
fn untracked_refusal_keeps_the_file_and_reports_its_exact_path() {
    let fixture = fixture();
    git(&fixture.root, &["checkout", "-q", "other"]);
    std::fs::write(fixture.root.join("created"), b"target\n").unwrap();
    git(&fixture.root, &["add", "created"]);
    git(&fixture.root, &["commit", "-qm", "created"]);
    git(&fixture.root, &["checkout", "-q", "main"]);
    std::fs::write(fixture.root.join("created"), b"untracked\n").unwrap();
    let mut transaction =
        adapter(&fixture).begin(request(&fixture, "refs/heads/other")).unwrap();
    prepared(&mut *transaction);
    transaction.commit().unwrap();
    let report = finish(&mut *transaction);
    assert_eq!(report.error, "WouldOverwrite");
    assert_eq!(report.blocked, Some(vec![b"created".to_vec()]));
    assert_eq!(
        std::fs::read(fixture.root.join("created")).unwrap(),
        b"untracked\n"
    );
    assert_eq!(git(&fixture.root, &["ls-files", "-z", "--", "created"]), []);
}
