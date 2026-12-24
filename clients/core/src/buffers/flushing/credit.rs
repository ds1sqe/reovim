//! Shared snapshot allocations charge once while any frozen batch retains them.

use super::{Draft, Error, Flush, Rc, Vec, history, text};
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
    /// Whether the next batch of `draft` may wait, and if so whether it
    /// must do so without a text of its own. Only plain edits behind
    /// another batch can. Texts take half of the room at most then, so
    /// that small batches find some.
    pub(super) fn admits(&self, draft: &Draft) -> Result<Option<bool>, Error> {
        let anchor = draft.working.as_ref().and_then(super::Working::anchor);
        let snapshots = unique(&draft.bytes, anchor);
        let edits = charge(draft)?;
        let mut extra = edits;
        for bytes in snapshots.into_iter().flatten() {
            extra = extra
                .checked_add(self.additional(bytes))
                .ok_or(Error::NoSpace)?;
        }
        let plain = draft.flush.is_some()
            && draft.paging.is_none()
            && !draft.readback
            && !draft.working.as_ref().is_some_and(|log| log.overflow);
        let room = BYTES.saturating_sub(self.used);
        if plain && extra > room.saturating_sub(BYTES / 2) {
            return Ok((edits <= room).then_some(true));
        }
        Ok((self.used == 0 || extra <= room).then_some(false))
    }

    /// The text that [`Flush::follows`] made for the batch now sent.
    pub(super) fn follows(&mut self, flush: &Flush) {
        self.used += flush.bytes.capacity();
        self.backings.insert(Rc::as_ptr(&flush.bytes), 1);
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
        if flush.late() {
            return;
        }
        let anchor = flush.image.as_ref().map(super::Image::anchor);
        for bytes in unique(&flush.bytes, anchor).into_iter().flatten() {
            self.used += self.additional(bytes);
            *self.backings.entry(Rc::as_ptr(bytes)).or_default() += 1;
        }
    }

    pub(super) fn release(&mut self, flush: &Flush) {
        self.used -= flush.credit;
        if flush.late() {
            return;
        }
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

pub(super) fn charge(draft: &Draft) -> Result<usize, Error> {
    let mut bytes = core::mem::size_of::<Flush>() + 65_536;
    if let Some(working) = &draft.working {
        bytes = bytes.checked_add(working.credit()?).ok_or(Error::NoSpace)?;
    }
    for edit in &draft.pending {
        let held = core::mem::size_of::<text::Edit>() + edit.text.len();
        bytes = bytes.checked_add(held).ok_or(Error::NoSpace)?;
    }
    for node in &draft.base()?.nodes {
        let held =
            2 * (core::mem::size_of::<history::Node>() + node.label.len());
        bytes = bytes.checked_add(held).ok_or(Error::NoSpace)?;
    }
    Ok(bytes)
}
