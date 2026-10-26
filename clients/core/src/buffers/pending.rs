//! Generation-fenced composition within the last uncommitted insertion.
use alloc::string::String;

use super::{Buffers, Calls, Draft, Error, Kind, Rd, canonical, spliced, text};

fn checked(
    draft: &Draft,
    expected: u64,
    edit: &text::Edit,
) -> Result<(), Error> {
    if draft.stale || draft.generation != expected {
        return Err(Error::Stale);
    }
    draft.revision()?;
    canonical::edit_boundary(&draft.bytes, edit, draft.readback)?;
    spliced(&draft.bytes, edit.at, edit.len, edit.text.as_bytes())?;
    Ok(())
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
        self.on(rd, |draft| checked(draft, expected, &edit))??;
        let merged = self.on(rd, |draft| composed(draft, &edit))??;
        let Some(merged) = merged else {
            return self.pending_append(ctx, rd, expected, edit);
        };
        let mut state = self.state.borrow_mut();
        let draft = super::drafted(&mut state, rd)?;
        checked(draft, expected, &edit)?;
        let next =
            spliced(&draft.bytes, edit.at, edit.len, edit.text.as_bytes())?;
        let last = draft.pending.len().checked_sub(1).ok_or(Error::Invalid)?;
        draft.content(next)?;
        draft.pending[last].text = merged;
        drop(state);
        self.syntax(rd, |syntax| {
            syntax.feed(ctx, core::slice::from_ref(&edit));
        })?;
        ctx.changed(rd, Kind::Modify)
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
