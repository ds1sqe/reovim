//! Shared snapshot allocations charge once while any frozen batch retains them.

use super::{Draft, Error, Flush, Rc, Vec, charge};
use alloc::collections::BTreeMap;

// Live working bytes are separate. One active oversize snapshot may proceed
// when nothing else is frozen; another freeze waits until it lands.
const BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(in crate::buffers) struct Credit {
    used: usize,
    backings: BTreeMap<*const Vec<u8>, usize>,
}

impl Credit {
    pub(super) fn admits(&self, draft: &Draft) -> Result<bool, Error> {
        let anchor = draft.working.as_ref().and_then(super::Working::anchor);
        let snapshots = unique(&draft.bytes, anchor);
        let mut extra = charge(draft)?;
        for bytes in snapshots.into_iter().flatten() {
            extra = extra
                .checked_add(self.additional(bytes))
                .ok_or(Error::NoSpace)?;
        }
        Ok(self.used == 0 || extra <= BYTES.saturating_sub(self.used))
    }

    fn additional(&self, bytes: &Rc<Vec<u8>>) -> usize {
        if self.backings.contains_key(&Rc::as_ptr(bytes)) {
            0
        } else {
            bytes.capacity()
        }
    }

    pub(super) fn retain(&mut self, flush: &Flush) {
        self.used += flush.credit;
        let anchor = flush.image.as_ref().map(super::Image::anchor);
        for bytes in unique(&flush.bytes, anchor).into_iter().flatten() {
            self.used += self.additional(bytes);
            *self.backings.entry(Rc::as_ptr(bytes)).or_default() += 1;
        }
    }

    pub(super) fn release(&mut self, flush: &Flush) {
        self.used -= flush.credit;
        let anchor = flush.image.as_ref().map(super::Image::anchor);
        for bytes in unique(&flush.bytes, anchor).into_iter().flatten() {
            self.release_backing(bytes);
        }
    }

    fn release_backing(&mut self, bytes: &Rc<Vec<u8>>) {
        let key = Rc::as_ptr(bytes);
        let count = self.backings.get_mut(&key).expect("retained snapshot");
        *count -= 1;
        if *count == 0 {
            self.backings.remove(&key);
            self.used -= bytes.capacity();
        }
    }

    pub(in crate::buffers) fn release_draft(&mut self, draft: &Draft) {
        if let Some(flush) = &draft.flush {
            self.release(flush);
        }
        for flush in &draft.queued {
            self.release(flush);
        }
    }
}

fn unique<'a>(
    bytes: &'a Rc<Vec<u8>>,
    anchor: Option<&'a Rc<Vec<u8>>>,
) -> [Option<&'a Rc<Vec<u8>>>; 2] {
    [Some(bytes), anchor.filter(|anchor| !Rc::ptr_eq(bytes, anchor))]
}
