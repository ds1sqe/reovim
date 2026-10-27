//! Guarded capture fences edits both between chunks and after the final read.

use alloc::{rc::Rc, vec, vec::Vec};
use core::cell::Cell;
use reovim_git_api::repository::File;
use reovim_kernel_interface::{Calls, process::Unsupported};
use reovim_sdk::ops;
use reovim_text_api::bytes;

use super::{Held, Job, Phase};
use crate::provider_tests::{buffer, suite};

#[test]
fn edits_during_capture_and_at_the_final_fence_are_stale() {
    for final_fence in [false, true] {
        capture_race(final_fence);
    }
}

fn capture_race(final_fence: bool) {
    let name =
        if final_fence { "git-capture-fence" } else { "git-capture-chunk" };
    let (rig, fixture) = suite(name);
    let length = if final_fence { super::STEP } else { super::STEP * 2 };
    std::fs::write(fixture.0.join("file"), vec![b'x'; length]).unwrap();
    let host = rig.host();
    let mut ctx = &host.own() as &dyn Calls;
    let (buffer, handle, expected) = buffer(ctx, "file");
    let file = File { path: b"file".to_vec(), buffer, expected };
    let mut job =
        Job::new(Rc::new(Unsupported), Vec::new(), Some((file, handle)));
    job.phase = Phase::Capture;
    let mut held = Held::new(Rc::new(Cell::new(0))).unwrap();
    assert!(!job.step(ctx, &mut held).unwrap_or_else(|e| panic!("{}", e.name)));
    assert!(!job.step(ctx, &mut held).unwrap_or_else(|e| panic!("{}", e.name)));
    assert_eq!(job.new, vec![b'x'; super::STEP]);
    bytes::Call(&mut ctx, handle)
        .replace(bytes::Replace {
            expected,
            edits: vec![bytes::Edit { at: 0, len: 1, bytes: vec![b'y'] }],
        })
        .unwrap();
    let Err(failure) = job.step(ctx, &mut held) else {
        panic!("concurrent Buffer edit was accepted");
    };
    assert_eq!(failure.name, "Stale");
    ops::close(ctx, handle).unwrap();
}

#[test]
fn captured_input_limit_refuses_before_materializing() {
    let (rig, fixture) = suite("git-capture-limit");
    let file = std::fs::File::create(fixture.0.join("file")).unwrap();
    file.set_len((super::INPUT + 1) as u64).unwrap();
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let (buffer, handle, expected) = buffer(ctx, "file");
    let file = File { path: b"file".to_vec(), buffer, expected };
    let mut job =
        Job::new(Rc::new(Unsupported), Vec::new(), Some((file, handle)));
    job.phase = Phase::Capture;
    let mut held = Held::new(Rc::new(Cell::new(0))).unwrap();
    let Err(failure) = job.step(ctx, &mut held) else {
        panic!("oversized capture was accepted");
    };
    assert_eq!(failure.name, "NoSpace");
    assert_eq!(job.new, []);
    ops::close(ctx, handle).unwrap();
}

#[test]
fn persistent_index_churn_exhausts_retries() {
    let mut job = Job::new(Rc::new(Unsupported), Vec::new(), None);
    let mut held = Held::new(Rc::new(Cell::new(0))).unwrap();
    job.index = vec![crate::parse::Index {
        mode: 0o100_644,
        stage: 0,
        oid: crate::parse::oid(&[b'a'; 40]).unwrap(),
    }];
    for _ in 0..2 {
        job.verified(&[], &mut held).unwrap_or_else(|e| panic!("{}", e.name));
        assert!(matches!(job.phase, Phase::Index));
    }
    let Err(failure) = job.verified(&[], &mut held) else {
        panic!("persistent index churn was accepted");
    };
    assert_eq!(failure.name, "Busy");
}
