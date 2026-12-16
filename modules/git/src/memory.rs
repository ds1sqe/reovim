//! Conservative retained reservations, shared by all result leases.

use alloc::{rc::Rc, vec::Vec};
use core::cell::Cell;
use reovim_kernel_interface::Error;

pub const TOTAL: usize = 64 << 20;
const FIXED: usize = 256 << 10;

pub struct Held {
    shared: Rc<Cell<usize>>,
    used: usize,
}

impl Held {
    pub(super) fn new(shared: Rc<Cell<usize>>) -> Result<Self, Error> {
        let mut held = Self { shared, used: 0 };
        held.claim(FIXED)?;
        Ok(held)
    }

    pub(super) fn claim(&mut self, bytes: usize) -> Result<(), Error> {
        let next =
            self.shared.get().checked_add(bytes).ok_or(Error::NoSpace)?;
        if next > TOTAL {
            return Err(Error::NoSpace);
        }
        self.shared.set(next);
        self.used += bytes;
        Ok(())
    }

    pub(super) fn vector<T>(
        &mut self,
        target: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), Error> {
        self.bounded(target, additional, usize::MAX)
    }

    pub(super) fn bounded<T>(
        &mut self,
        target: &mut Vec<T>,
        additional: usize,
        limit: usize,
    ) -> Result<(), Error> {
        let needed =
            target.len().checked_add(additional).ok_or(Error::NoSpace)?;
        if needed > limit {
            return Err(Error::NoSpace);
        }
        if needed <= target.capacity() {
            return Ok(());
        }
        let capacity =
            needed.max(target.capacity().saturating_mul(2)).max(16).min(limit);
        let bytes = (capacity - target.capacity())
            .checked_mul(core::mem::size_of::<T>())
            .ok_or(Error::NoSpace)?;
        self.claim(bytes)?;
        target
            .try_reserve_exact(capacity - target.len())
            .inspect_err(|_| self.release(bytes))
            .map_err(|_| Error::NoSpace)
    }

    pub(super) fn discard<T>(&mut self, target: &mut Vec<T>) {
        let bytes = target.capacity() * core::mem::size_of::<T>();
        *target = Vec::new();
        self.release(bytes);
    }

    fn release(&mut self, bytes: usize) {
        self.shared.set(self.shared.get() - bytes);
        self.used -= bytes;
    }

    pub(super) fn retain(&mut self, bytes: usize) {
        let retained = bytes.saturating_add(FIXED).min(self.used);
        self.release(self.used - retained);
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.shared.set(self.shared.get() - self.used);
    }
}
