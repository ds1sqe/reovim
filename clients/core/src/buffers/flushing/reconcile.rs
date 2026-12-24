//! Owner-ordered readback resolves a cancelled observation, never rolls back.

use super::{Error, Flush, Part, Stage, canonical, decode, history, readback};
use crate::buffers::predicted;

impl Flush {
    /// The number of the state this write made, if it is the head and
    /// the newest of `tree`. The older ones say nothing: the Server may
    /// have dropped some for bytes that the draft still lists.
    fn made(&self, tree: &history::Tree) -> Option<u64> {
        let newest = tree.nodes.last()?;
        let ours = (newest.id, newest.parent) == (tree.head, self.expected);
        ours.then_some(newest.id)
    }

    pub(super) fn reconcile_head(
        &mut self,
        bytes: &[u8],
        readback: bool,
    ) -> Result<(), Error> {
        let tree: history::Tree = decode(bytes)?;
        if tree.head == self.expected
            && predicted::next(&tree) == self.step_head()
        {
            self.resolved = true;
            self.part = Part::Send;
            return Err(Error::Cancelled);
        }
        self.numbered(self.made(&tree).ok_or(Error::Stale)?)?;
        self.tree = Some(tree);
        self.server = 0;
        self.part = if readback {
            Part::ReconcileCorrections
        } else {
            Part::ReconcileRead
        };
        self.stage = Stage::Submit;
        Ok(())
    }

    pub(super) fn reconcile_corrections(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let change: readback::Changed = decode(bytes)?;
        if change.revision != self.predicted.head {
            return Err(Error::Stale);
        }
        canonical::unchanged(&self.bytes, self.geometry, &change)?;
        self.corrections = Some(change);
        self.part = Part::ReconcileRead;
        self.stage = Stage::Submit;
        Ok(())
    }

    pub(super) fn reconcile_bytes(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), Error> {
        if !bytes.is_empty() {
            return self.keep_bytes(bytes);
        }
        if !self
            .image_matches(self.server, &[])?
            .unwrap_or(self.server == self.bytes.len())
        {
            return Err(Error::Stale);
        }
        self.part = Part::ReconcileFence;
        self.stage = Stage::Submit;
        Ok(())
    }

    fn keep_bytes(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let matches = match self.image_matches(self.server, bytes)? {
            Some(matches) => matches,
            None => canonical::matches(
                &self.bytes,
                self.geometry,
                self.corrections.as_ref(),
                self.server,
                bytes,
            )?,
        };
        if !matches {
            return Err(Error::Stale);
        }
        self.server += bytes.len();
        self.stage = Stage::Submit;
        Ok(())
    }

    pub(super) fn reconcile_fence(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let tree: history::Tree = decode(bytes)?;
        let before = self.tree.as_ref().ok_or(Error::Invalid)?;
        if tree.head != before.head || tree.nodes != before.nodes {
            return Err(Error::Stale);
        }
        self.tree = Some(tree);
        self.accept_image()?;
        if self.next_step() {
            return Ok(());
        }
        self.resolved = true;
        self.page_after_history();
        self.server = 0;
        Ok(())
    }
}
