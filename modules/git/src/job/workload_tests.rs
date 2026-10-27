//! Timed public-source/process work, with generated 100-hunk and 8 MiB inputs.

use alloc::{rc::Rc, vec, vec::Vec};
use core::cell::Cell;
use reovim_git_api::repository::File;
use reovim_host::process::Service;
use reovim_kernel_interface::Calls;
use reovim_kernel_runtime::{Heap, Kernel, Limits};
use reovim_sdk::ops;
use std::time::{Duration, Instant};

use super::{Answer, Held, Job};
use crate::{
    oracle_tests::Fixture,
    provider_tests::{buffer, program},
};

fn workload(name: &str, old: &[u8], new: &[u8], expected: usize) {
    let fixture = Fixture::new(name);
    fixture.git(&[b"init", b"--initial-branch=main"]);
    let kernel =
        Kernel::new(reovim_host::clock::now, Heap::default, Limits::default());
    let fs = reovim_module_fs::boot(fixture.0.to_str().unwrap());
    kernel.load("fs", fs.module, fs.drivers).unwrap();
    let text = reovim_module_text::boot("");
    let owner = kernel.load("text", text.module, text.drivers).unwrap();
    std::fs::write(fixture.0.join("file"), old).unwrap();
    fixture.git(&[b"add", b"file"]);
    std::fs::write(fixture.0.join("file"), new).unwrap();
    let ctx = &kernel.calls(owner) as &dyn Calls;
    let (buffer, handle, revision) = buffer(ctx, "file");
    let file = File { path: b"file".to_vec(), buffer, expected: revision };
    let service = Rc::new(Service::new(
        "module.git",
        vec![program(&fixture, b"/usr/bin/git")],
        None,
    ));
    let cwd = fixture.0.to_str().unwrap().as_bytes().to_vec();
    let mut job = Job::new(service, cwd, Some((file, handle)));
    let mut held = Held::new(Rc::new(Cell::new(0))).unwrap();
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let phase = job.phase;
        let start = Instant::now();
        let outcome = job.step(ctx, &mut held);
        let elapsed = start.elapsed().as_nanos();
        std::println!(
            concat!("{{\"workload\":\"{}\",", "\"phase\":\"{:?}\",\"ns\":{}}}"),
            name,
            phase,
            elapsed,
        );
        let done = outcome.unwrap_or_else(|e| panic!("{}", e.name));
        if done {
            break;
        }
        assert!(Instant::now() < end, "Git work did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    let Answer::File { hunks, patch, .. } = job.finish() else {
        panic!("expected file work");
    };
    assert_eq!(hunks.len(), expected, "generated hunk workload");
    assert!(patch.windows(4).any(|bytes| bytes == b"@@ -"));
    assert!(hunks.iter().all(|hunk| hunk.index_len > 0 && hunk.buffer_len > 0));
    ops::close(ctx, handle).unwrap();
}

#[test]
fn one_hundred_hunks_preserve_individual_line_spans() {
    let old: Vec<_> = (0..100)
        .flat_map(|i| alloc::format!("keep{i}\nold{i}\n").into_bytes())
        .collect();
    let new: Vec<_> = (0..100)
        .flat_map(|i| alloc::format!("keep{i}\nnew{i}\n").into_bytes())
        .collect();
    workload("git-100-hunks", &old, &new, 100);
}

#[test]
fn eight_mib_capture_and_comparison_finish_in_bounded_steps() {
    let mut old = vec![b'x'; 8 << 20];
    for (i, line) in old.chunks_mut(1024).enumerate() {
        line[..8].copy_from_slice(alloc::format!("{i:08x}").as_bytes());
        line[1023] = b'\n';
    }
    let mut new = old.clone();
    new[4 << 20] = b'y';
    workload("git-8-mib", &old, &new, 1);
}
