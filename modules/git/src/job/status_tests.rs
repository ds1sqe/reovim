//! Escaped text and typed records share the completed status storage limit.

use alloc::{rc::Rc, vec, vec::Vec};
use core::cell::Cell;
use reovim_kernel_interface::{Calls, process::Unsupported};
use reovim_rig::Rig;

use super::{Held, Job, Phase};

#[test]
fn completed_status_charges_both_paths_and_escaped_text() {
    let rig = Rig::new("git-retained-status");
    let host = rig.host();
    let ctx = &host.own() as &dyn Calls;
    let mut job = Job::new(Rc::new(Unsupported), Vec::new(), None);
    for i in 0..700 {
        let mut path = vec![255; 3500];
        for separator in path.iter_mut().skip(200).step_by(201) {
            *separator = b'/';
        }
        path.extend(alloc::format!("{i:04}").as_bytes());
        let row = [b"? ".as_slice(), &path].concat();
        job.status.record(&row).unwrap();
    }
    job.phase = Phase::StatusPages;
    let mut held = Held::new(Rc::new(Cell::new(0))).unwrap();
    held.claim(8 << 20).unwrap();
    for _ in 0..700 {
        let outcome = job.step(ctx, &mut held);
        if let Err(failure) = outcome {
            assert_eq!(failure.name, "NoSpace");
            return;
        }
        assert!(
            !outcome.unwrap_or_else(|failure| panic!("{}", failure.name)),
            "oversized completed status was accepted"
        );
    }
    panic!("bounded status work did not finish");
}
