//! Edits of a draft, which only bytes that are UTF-8 take.

use alloc::vec::Vec;

use super::{Draft, Error, Rc, canonical, paging, spliced, text};

impl Draft {
    /// Whether an edit can be counted in the text the bytes are shown
    /// as. They are read once each time they change hands: one more
    /// look at a long text at every key typed would be felt.
    fn is_utf8(&self) -> bool {
        // The Weak keeps its address from being given to other bytes.
        if self.utf8.borrow().as_ptr() == Rc::as_ptr(&self.bytes) {
            return true;
        }
        let valid = core::str::from_utf8(&self.bytes).is_ok();
        if valid {
            self.utf8.replace(Rc::downgrade(&self.bytes));
        }
        valid
    }

    /// The bytes after `edits`, and whether they are UTF-8 for certain.
    pub(super) fn edited_bytes(
        &self,
        edits: &[text::Edit],
    ) -> Result<(Vec<u8>, bool), Error> {
        if self.stale.is_some() {
            return Err(Error::Stale);
        }
        if self.byte_source {
            return Err(Error::Denied);
        }
        self.revision()?;
        // Whoever edits counts places in the text it was shown, and
        // bytes that are not UTF-8 are shown as another text.
        if !self.is_utf8() {
            return Err(Error::Denied);
        }
        let mut next = self.bytes.as_ref().clone();
        let mut whole = true;
        for edit in edits {
            let edit = paging::local(self, edit)?;
            whole &= canonical::edit_boundary(&next, &edit, true).is_ok();
            canonical::edit_boundary(&next, &edit, self.readback)?;
            next = spliced(&next, edit.at, edit.len, edit.text.as_bytes())?;
        }
        paging::validate_body(self.paging.as_ref(), &next)?;
        Ok((next, whole))
    }

    pub(super) fn edited(
        &mut self,
        (bytes, utf8): (Vec<u8>, bool),
    ) -> Result<(), Error> {
        self.content(bytes)?;
        if utf8 {
            self.utf8.replace(Rc::downgrade(&self.bytes));
        }
        Ok(())
    }
}
