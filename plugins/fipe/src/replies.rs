//! Reply resources retain the epoch of the Session that produced them.

use alloc::vec::Vec;

use reovim_kernel_interface::{Calls, DriverId, Error, Rd};

use crate::{Loaded, Surface, exec};

impl Loaded {
    pub(super) fn session_epoch(&self, surface: &Surface) -> Option<u64> {
        self.executors.borrow().get(surface).map(|session| session.epoch)
    }

    pub(super) fn returned(
        &self,
        surface: &Surface,
        epoch: u64,
        executor: exec::Executor,
    ) -> Result<(), Error> {
        let mut sessions = self.executors.borrow_mut();
        let session = sessions.get_mut(surface).ok_or(Error::Stale)?;
        if session.epoch != epoch {
            return Err(Error::Stale);
        }
        session.executor = Some(executor);
        Ok(())
    }

    pub(super) fn reply(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        surface: &Surface,
        epoch: u64,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        if self.session_epoch(surface) != Some(epoch) {
            return Err(Error::Stale);
        }
        let rd = self.cells.open(ctx, DriverId(0), parent, bytes)?;
        if self.session_epoch(surface) != Some(epoch) {
            let _ = self.cells.close(ctx, rd);
            return Err(Error::Stale);
        }
        self.replies.borrow_mut().insert(rd, (surface.clone(), epoch));
        Ok(rd)
    }

    pub(super) fn current_reply(&self, rd: Rd) -> Result<(), Error> {
        let replies = self.replies.borrow();
        let Some((surface, epoch)) = replies.get(&rd) else { return Ok(()) };
        if self.session_epoch(surface) != Some(*epoch) {
            return Err(Error::Stale);
        }
        Ok(())
    }
}
