//! Owner-ordered readback resolves a cancelled observation, never rolls back.

use super::{Error, Flush, Part, Stage, canonical, decode, history, readback};

impl Flush {
    pub(super) fn reconcile_head(
        &mut self,
        bytes: &[u8],
        readback: bool,
    ) -> Result<(), Error> {
        let tree: history::Tree = decode(bytes)?;
        let predicted = self.step_tree();
        let (_, base) = predicted.nodes.split_last().ok_or(Error::Invalid)?;
        if tree.head == self.expected && tree.nodes == base {
            self.resolved = true;
            self.part = Part::Send;
            return Err(Error::Cancelled);
        }
        let (node, before) = tree.nodes.split_last().ok_or(Error::Stale)?;
        let expected_head = predicted.head;
        if tree.head != expected_head
            || node.id != expected_head
            || node.parent != self.expected
            || before != base
        {
            return Err(Error::Stale);
        }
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
        if self.next_step()? {
            return Ok(());
        }
        self.resolved = true;
        self.page_after_history();
        self.server = 0;
        Ok(())
    }
}
