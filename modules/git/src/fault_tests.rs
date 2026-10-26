//! Real native failures remain explicit, bounded and cancellable.

use alloc::{rc::Rc, vec, vec::Vec};
use reovim_git_api::{repository, result};
use reovim_host::process::Service;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;
use std::{
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    time::{Duration, Instant},
};

use crate::provider_tests::{complete, program, repository, suite_with};

fn failure(
    name: &str,
    executable: &[u8],
    script: Option<&[u8]>,
) -> result::State {
    let (rig, _fixture) = suite_with(name, |fixture| {
        let mut grant = program(fixture, executable);
        if let Some(script) = script {
            let path = fixture.0.join("fixture-git");
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(
                &path,
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
            grant.executable = path.as_os_str().as_bytes().to_vec();
        }
        Rc::new(Service::new("module.git", vec![grant], None))
    });
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    let state = complete(ctx, h);
    assert!(
        result::Call(&mut ctx, h)
            .status(result::Page { first: 0, count: 1 })
            .is_err()
    );
    let text = ops::read(ctx, h, 0, 65536).unwrap();
    assert!(!text.contains(&255));
    assert!(!text.contains(&0));
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
    rig.unload("git").unwrap();
    state
}

#[test]
fn absent_git_and_failed_git_have_distinct_results() {
    assert_eq!(
        failure("git-missing", b"/reovim-no-such-git", None).error,
        "Unavailable"
    );
    let script = concat!(
        "#!/bin/sh\ncase \"$*\" in\n",
        "*rev-parse*) printf 'true\\nfalse\\n\\nsha1\\n';;\n",
        "*) printf 'bad\\377\\n' >&2; exit 7;;\nesac\n",
    );
    let state = failure("git-failed", b"/usr/bin/git", Some(script.as_bytes()));
    assert_eq!(state.error, "GitFailed");
    assert_eq!(state.detail, b"bad\xff\n");
}

#[test]
fn oversized_diagnostic_fails_without_a_truncated_detail() {
    let script = concat!(
        "#!/bin/sh\ni=0\nwhile [ $i -lt 4097 ]; do\n",
        "printf x >&2\ni=$((i+1))\ndone\nexit 1\n",
    );
    let state = failure(
        "git-stderr-pressure",
        b"/usr/bin/git",
        Some(script.as_bytes()),
    );
    assert_eq!(state.error, "NoSpace");
    assert_eq!(state.detail, []);
}

#[test]
fn missing_process_authority_is_denied_without_an_empty_success() {
    let (rig, _fixture) = suite_with("git-denied", |_| {
        Rc::new(Service::new("module.git", Vec::new(), None))
    });
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    assert_eq!(complete(ctx, h).error, "Denied");
    assert_eq!(
        result::Call(&mut ctx, h).status(result::Page { first: 0, count: 0 }),
        Err(Error::Denied)
    );
    ops::close(ctx, h).unwrap();
    ops::close(ctx, rh).unwrap();
}

#[test]
fn last_result_reader_cancels_the_real_child() {
    let (rig, fixture) = suite_with("git-cancel", |fixture| {
        let script = fixture.0.join("fixture-git");
        std::fs::write(
            &script,
            b"#!/bin/sh\nprintf '%s' \"$$\" > pid\nexec /bin/sleep 30\n",
        )
        .unwrap();
        std::fs::set_permissions(
            &script,
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let grant = program(fixture, script.as_os_str().as_bytes());
        Rc::new(Service::new("module.git", vec![grant], None))
    });
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (_, rh) = repository(ctx);
    let work = repository::Call(&mut ctx, rh).status().unwrap();
    let h = ctx.open(work, Rights::READ).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        let pid = std::fs::read_to_string(fixture.0.join("pid"))
            .ok()
            .and_then(|text| text.parse::<u32>().ok());
        if let Some(pid) = pid {
            break pid;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    };
    let process = std::path::PathBuf::from(alloc::format!("/proc/{pid}"));
    assert!(process.exists());
    ops::close(ctx, h).unwrap();
    while process.exists() {
        assert!(Instant::now() < end, "cancelled Git child survived");
        std::thread::sleep(Duration::from_millis(1));
    }
    ops::close(ctx, rh).unwrap();
    rig.unload("git").unwrap();
    rig.unload("fs").unwrap();
}
