//! Generation-fenced composition within the last uncommitted insertion.
use alloc::{string::String, vec::Vec};

use super::{Buffers, Calls, Draft, Error, Kind, Rd, text};

fn current(draft: &Draft, expected: u64) -> Result<(), Error> {
    if draft.command.is_some() {
        return Err(Error::Busy);
    }
    if draft.stale.is_some() || draft.generation != expected {
        return Err(Error::Stale);
    }
    if draft.byte_source {
        return Err(Error::Denied);
    }
    draft.revision().map(|_| ())
}

fn checked(
    draft: &Draft,
    expected: u64,
    edit: &text::Edit,
) -> Result<(Vec<u8>, bool), Error> {
    current(draft, expected)?;
    draft.edited_bytes(core::slice::from_ref(edit))
}

fn composed(draft: &Draft, edit: &text::Edit) -> Result<Option<String>, Error> {
    let Some(last) = draft.pending.last() else { return Ok(None) };
    let Some(offset) = edit.at.checked_sub(last.at) else { return Ok(None) };
    let from = usize::try_from(offset).map_err(|_| Error::Invalid)?;
    let len = usize::try_from(edit.len).map_err(|_| Error::Invalid)?;
    let to = from.checked_add(len).ok_or(Error::Invalid)?;
    if last.len != 0 || to > last.text.len() {
        return Ok(None);
    }
    if last.text.get(from..to).is_none() {
        return Err(Error::Invalid);
    }
    let length = last.text.len() - len + edit.text.len();
    if length > 1 << 20 {
        return Err(Error::NoSpace);
    }
    let mut merged = last.text.clone();
    merged.replace_range(from..to, &edit.text);
    Ok(Some(merged))
}

impl Buffers {
    pub(super) fn pending_replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        edit: text::Edit,
    ) -> Result<(), Error> {
        self.on(rd, |draft| current(draft, expected))??;
        self.paged_edits(ctx, rd, core::slice::from_ref(&edit))?;
        self.on(rd, |draft| checked(draft, expected, &edit))??;
        let merged = self.on(rd, |draft| composed(draft, &edit))??;
        let Some(merged) = merged else {
            return self.pending_append(ctx, rd, expected, edit);
        };
        let mut state = self.state.borrow_mut();
        let draft = super::drafted(&mut state, rd)?;
        let next = checked(draft, expected, &edit)?;
        let last = draft.pending.len().checked_sub(1).ok_or(Error::Invalid)?;
        let local = super::paging::local(draft, &edit)?;
        let at = usize::try_from(local.at).map_err(|_| Error::Invalid)?;
        let mut working = draft
            .working
            .clone()
            .unwrap_or_else(|| super::Working::new(draft.bytes.clone(), at));
        working.edit(local.at, local.len, local.text.len())?;
        draft.edited(next)?;
        draft.working = Some(working);
        draft.pending[last].text = merged;
        drop(state);
        self.syntax(rd, |syntax| {
            syntax.feed(ctx, core::slice::from_ref(&edit));
        })?;
        ctx.changed(rd, Kind::Modify)
    }

    /// Room for more edits, what is pending flushed where there is none.
    pub(super) fn reserve_pending(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        edits: usize,
        bytes: usize,
    ) -> Result<bool, Error> {
        if self.on(rd, |draft| !draft.over_budget(edits, bytes))? {
            return Ok(false);
        }
        match self.flushed(ctx, rd) {
            Ok(()) | Err(Error::NoSpace) => {}
            Err(error) => return Err(error),
        }
        self.on(rd, |draft| draft.overflow(edits, bytes))
    }

    fn pending_append(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        edit: text::Edit,
    ) -> Result<(), Error> {
        <Self as super::draft::Api>::reserve(self, ctx, rd, 1)?;
        self.on(rd, |draft| checked(draft, expected, &edit))??;
        self.edited(ctx, rd, 0, &[edit])
    }
}

#[cfg(test)]
mod tests;
