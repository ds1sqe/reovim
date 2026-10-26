#![allow(unsafe_code)]
//! Observe final native stop and library close between sequential owners.
use std::cell::RefCell;
use std::sync::{Arc, Weak, mpsc};
use std::time::Duration;

use reovim_host::{native, wake};
use reovim_kernel_abi::work::BindJobs;
use reovim_kernel_abi::{RvModule, boot_with_jobs};
use reovim_kernel_interface::Booted;

thread_local! {
    static RELEASED: RefCell<Option<mpsc::Receiver<()>>> =
        const { RefCell::new(None) };
}

struct Keep {
    library: Option<Arc<native::Library>>,
    released: mpsc::Sender<()>,
}

impl Drop for Keep {
    fn drop(&mut self) {
        drop(self.library.take());
        let _ = self.released.send(());
    }
}

pub fn released() {
    if let Some(ready) = RELEASED.take() {
        ready.recv_timeout(Duration::from_secs(5)).expect("native close");
    }
}

pub fn load(
    wake: Option<wake::Sender>,
    wrap: impl FnOnce(BindJobs) -> BindJobs,
) -> (String, Booted, Weak<native::Library>) {
    released();
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let library = Arc::new(native::load(&path).unwrap());
    let weak = Arc::downgrade(&library);
    let entry = native::entry(&library).unwrap();
    let bind = native::symbol(&library, c"rv_module_bind_jobs").unwrap();
    // SAFETY: this test built both exports from the in-tree payload.
    let entry: unsafe extern "C" fn() -> *const RvModule =
        unsafe { std::mem::transmute(entry) };
    let bind: BindJobs = unsafe { std::mem::transmute(bind) };
    let (tx, rx) = mpsc::channel();
    let keep = Arc::new(Keep { library: Some(library), released: tx });
    // SAFETY: keep pins the payload until its final stop has returned.
    let (name, booted) =
        unsafe { boot_with_jobs(entry(), keep, wrap(bind), wake) }.unwrap();
    RELEASED.set(Some(rx));
    (name, booted, weak)
}
