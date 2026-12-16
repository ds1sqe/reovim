//! Two exact edit paths compete for the last part of the shared budget.

use super::*;
use alloc::string::String;
use core::cell::Cell;
use reovim_kernel_interface::{Rd, process::Unsupported};

fn captured(shared: &Rc<Cell<usize>>) -> (Job, Held) {
    let file = File { path: b"plan".to_vec(), buffer: Rd(1), expected: 1 };
    let mut job =
        Job::new(Rc::new(Unsupported), Vec::new(), Some((file, Handle(1))));
    let mut held = Held::new(shared.clone()).unwrap();
    for (target, text) in [(&mut job.old, b"old\n"), (&mut job.new, b"new\n")] {
        held.vector(target, 500 * text.len()).unwrap();
        target.extend(text.repeat(500));
    }
    job.verified(&[]).unwrap_or_else(|e| panic!("{}", e.name));
    (job, held)
}

fn finish(job: &mut Job, held: &mut Held) {
    while job.phase != Phase::Done {
        job.compare(held).unwrap_or_else(|e| panic!("{}", e.name));
    }
    let hunk = &job.patch.hunks[0];
    assert_eq!((hunk.index_lines, hunk.buffer_lines), (500, 500));
    let patch = String::from_utf8_lossy(&job.patch.bytes);
    assert!(patch.contains("-old\n+new\n"));
}

#[test]
fn competing_comparisons_finish_in_turn_after_one_releases_its_space() {
    // Six MiB fits either trace, but not two 1,000-edit traces together.
    let shared = Rc::new(Cell::new(58 << 20));
    let (mut first, mut a) = captured(&shared);
    let (mut second, mut b) = captured(&shared);
    loop {
        assert_ne!(first.phase, Phase::Done, "no pressure observed");
        if let Err(failure) = first.compare(&mut a) {
            assert_eq!(failure.name, "NoSpace");
            break;
        }
        second.compare(&mut b).unwrap_or_else(|e| panic!("{}", e.name));
    }
    drop((first, a));
    finish(&mut second, &mut b);
    let (mut retry, mut a) = captured(&shared);
    finish(&mut retry, &mut a);
    assert_eq!(retry.patch.bytes, second.patch.bytes);
    drop((retry, a, second, b));
    assert_eq!(shared.get(), 58 << 20);
}

#[test]
fn patch_growth_needs_space_after_the_edit_path_is_released() {
    let shared = Rc::default();
    let (mut job, mut held) = captured(&shared);
    let inputs = shared.get();
    while job.phase != Phase::Render {
        job.compare(&mut held).unwrap_or_else(|e| panic!("{}", e.name));
    }
    // Only the line tables and hunk spans still serve the renderer.
    let lines = job.old_lines.items.capacity() + job.new_lines.items.capacity();
    let tables = lines * core::mem::size_of::<crate::lines::Line>();
    let hunks =
        job.patch.hunks.capacity() * core::mem::size_of::<result::Hunk>();
    assert_eq!(shared.get(), inputs + tables + hunks);

    let mut other = Held::new(shared.clone()).unwrap();
    other.claim(crate::memory::TOTAL - shared.get()).unwrap();
    let Err(failure) = job.compare(&mut held) else {
        panic!("patch grew without space");
    };
    assert_eq!(failure.name, "NoSpace");
    assert_eq!(job.patch.bytes, []);
    drop((job, held, other));
    assert_eq!(shared.get(), 0);
}
