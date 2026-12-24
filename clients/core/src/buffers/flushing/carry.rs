//! What the server wrote anew for one batch, under the batches after it.

use core::ops::Range;

use reovim_kernel_interface::Error;
use reovim_text_api::{readback, text};

use super::{Box, Credit, Draft, Flush, Vec, canonical, install_metadata};

impl Draft {
    /// Whether what the server writes anew can be put under each edit
    /// made since: they leave all other text in its place.
    pub(super) fn carries(&self) -> bool {
        let flushes = self.flush.iter().chain(&self.queued);
        let working = self.working.as_ref();
        !working.is_some_and(|log| log.overflow)
            && self.pending.iter().all(in_place)
            && flushes
                .into_iter()
                .all(|f| f.composer.is_none() && f.edits.iter().all(in_place))
    }
}

const fn in_place(edit: &text::Edit) -> bool {
    edit.len == edit.text.len() as u64
}

impl Flush {
    /// Put the corrections of this batch under the edits behind it.
    /// `false` where there are none of either.
    pub(super) fn carried(
        &self,
        draft: &mut Draft,
        credit: &mut Credit,
    ) -> Result<bool, Error> {
        let later = draft.working.is_some() || !draft.queued.is_empty();
        let Some(change) = self.corrections.as_ref().filter(|_| later) else {
            return Ok(false);
        };
        let tree = self.tree.clone().ok_or(Error::Invalid)?;
        let moved = self.geometry.stride.is_some()
            && canonical::Geometry::of(draft) != self.geometry;
        if tree.head != self.predicted.head
            || change.revision != tree.head
            || moved
            || !draft.carries()
            || canonical::unchanged(&self.bytes, self.geometry, change)?
        {
            return Ok(false);
        }
        let mut change = change.clone();
        for flush in &mut draft.queued {
            uncover(&mut change.edits, &flush.edits)?;
            credit.release(flush);
            let fits = canonical::put(&mut flush.bytes, self.geometry, &change);
            credit.retain(flush);
            fits?;
        }
        if let Some(log) = &mut draft.working {
            canonical::put(log.base_mut(), self.geometry, &change)?;
        }
        uncover(&mut change.edits, &draft.pending)?;
        if canonical::put(&mut draft.bytes, self.geometry, &change)? {
            let before = draft.generation;
            draft.generation = before.checked_add(1).ok_or(Error::NoSpace)?;
            change.revision = draft.generation;
            draft.corrections = Some(Box::new((before, change)));
        }
        for flush in &mut draft.queued {
            flush.shown = draft.generation;
        }
        install_metadata(draft, tree, self.page_shape.clone())?;
        Ok(true)
    }
}

/// Leave of `patches` what no edit of `later` has written over.
fn uncover(
    patches: &mut Vec<readback::Patch>,
    later: &[text::Edit],
) -> Result<(), Error> {
    for edit in later {
        let mut left = Vec::new();
        for patch in patches.iter() {
            let end = patch.at + patch.text.len() as u64;
            let from = edit.at.clamp(patch.at, end);
            let to = (edit.at + edit.len).clamp(from, end);
            left.extend(part(patch, patch.at..from)?);
            left.extend(part(patch, to..end)?);
        }
        *patches = left;
    }
    Ok(())
}

/// The text of `patch` that stands at `range`, if any.
fn part(
    patch: &readback::Patch,
    range: Range<u64>,
) -> Result<Option<readback::Patch>, Error> {
    if range.is_empty() {
        return Ok(None);
    }
    let index = |at: u64| usize::try_from(at - patch.at).ok();
    let text = index(range.start)
        .zip(index(range.end))
        .and_then(|(from, to)| patch.text.get(from..to))
        .ok_or(Error::Stale)?;
    Ok(Some(readback::Patch { at: range.start, text: text.into() }))
}

#[cfg(test)]
#[path = "carry_tests.rs"]
mod tests;
