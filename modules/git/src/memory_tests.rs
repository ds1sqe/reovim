//! Reservations refuse pressure and recover when their result retires.

use alloc::rc::Rc;
use core::cell::Cell;
use reovim_kernel_interface::Error;

use crate::memory::Held;

#[test]
fn aggregate_pressure_and_completion_release_reservations() {
    let shared = Rc::new(Cell::new(0));
    let mut first = Held::new(shared.clone()).unwrap();
    first.claim(63 << 20).unwrap();
    let mut second = Held::new(shared.clone()).unwrap();
    assert_eq!(second.claim(1 << 20), Err(Error::NoSpace));
    first.retain(1024);
    assert_eq!(shared.get(), 2 * (256 << 10) + 1024);
    second.claim(1 << 20).unwrap();
    drop(first);
    drop(second);
    assert_eq!(shared.get(), 0, "last result releases all reservations");
}
