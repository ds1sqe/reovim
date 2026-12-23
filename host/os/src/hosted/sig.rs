//! A raw terminal delivers Ctrl-C as a key. An external SIGINT must
//! leave through the same terminal cleanup as SIGTERM or SIGHUP.

use core::ffi::c_int;
use core::sync::atomic::Ordering;

const SIGHUP: c_int = 1;
const SIGINT: c_int = 2;
const SIGTERM: c_int = 15;
const SIGSTOP: c_int = 19;
const SIGTSTP: c_int = 20;

unsafe extern "C" {
    fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
    fn raise(sig: c_int) -> c_int;
}

extern "C" fn stop(_: c_int) {
    super::STOP.store(true, Ordering::Relaxed);
}

extern "C" fn interrupt(_: c_int) {
    if super::ACTIVE.load(Ordering::Relaxed) {
        super::STOP.store(true, Ordering::Relaxed);
    } else {
        super::INTERRUPT.store(true, Ordering::Relaxed);
    }
}

extern "C" fn suspend(_: c_int) {
    super::SUSPEND.store(true, Ordering::Relaxed);
}

pub fn pause() -> Result<(), super::Error> {
    // SAFETY: SIGSTOP stops this process after terminal cleanup;
    // execution continues here when the job receives SIGCONT.
    if unsafe { raise(SIGSTOP) } != 0 {
        return Err(super::Error::Io);
    }
    Ok(())
}

pub fn install() {
    // SAFETY: `stop` stores one bool and calls nothing, so it may
    // run at any point; the old handlers are not needed back.
    unsafe {
        signal(SIGHUP, stop);
        signal(SIGTERM, stop);
        signal(SIGTSTP, suspend);
    }
}

pub fn interrupt_install() {
    // SAFETY: as `install`, the handler only accesses atomics.
    unsafe {
        signal(SIGINT, interrupt);
    }
}
