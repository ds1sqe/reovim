//! Bounded post-flush corrections have their own visible-generation tokens.

use alloc::vec::Vec;
use core::ops::Range;

use reovim_kernel_interface::Error;
use reovim_text_api::{history, readback, text};

use super::{Buffers, Calls, Draft, Rc, Rd};

fn index(at: u64) -> Result<usize, Error> {
    usize::try_from(at).map_err(|_| Error::Invalid)
}

fn boundary(bytes: &[u8], at: usize) -> bool {
    at == bytes.len() || bytes.get(at).is_some_and(|b| b & 0xc0 != 0x80)
}

pub(super) fn edit_boundary(
    bytes: &[u8],
    edit: &text::Edit,
    projection: bool,
) -> Result<(), Error> {
    if !projection {
        return Ok(());
    }
    let from = index(edit.at)?;
    let to = index(edit.at.checked_add(edit.len).ok_or(Error::Invalid)?)?;
    if !boundary(bytes, from) || !boundary(bytes, to) {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate(
    bytes: &[u8],
    change: &readback::Changed,
) -> Result<Vec<Range<usize>>, Error> {
    if change.length != bytes.len() as u64 || change.revision == 0 {
        return Err(Error::Invalid);
    }
    if change.edits.len() > 256 {
        return Err(Error::NoSpace);
    }
    let (mut previous, mut total) = (0, 0_usize);
    let mut ranges = Vec::new();
    for patch in &change.edits {
        let from = index(patch.at)?;
        let to = from.checked_add(patch.text.len()).ok_or(Error::Invalid)?;
        if from < previous || !boundary(bytes, from) || !boundary(bytes, to) {
            return Err(Error::Invalid);
        }
        total = total.checked_add(patch.text.len()).ok_or(Error::NoSpace)?;
        if total > 65_536 {
            return Err(Error::NoSpace);
        }
        previous = to;
        ranges.push(from..to);
    }
    Ok(ranges)
}

pub(super) fn corrected(
    draft: &mut Draft,
    before: u64,
    tree: history::Tree,
    mut change: readback::Changed,
) -> Result<bool, Error> {
    if draft.generation != before || tree.head != change.revision {
        return Err(Error::Stale);
    }
    let ranges = validate(&draft.bytes, &change)?;
    let changed = different(&draft.bytes, &change, &ranges);
    let generation =
        before.checked_add(u64::from(changed)).ok_or(Error::NoSpace)?;
    let bytes = Rc::make_mut(&mut draft.bytes);
    for (patch, range) in change.edits.iter().zip(ranges) {
        bytes[range].copy_from_slice(patch.text.as_bytes());
    }
    draft.generation = generation;
    change.revision = generation;
    draft.corrections = Some((before, change));
    draft.tree = Some(tree);
    draft.pending.clear();
    draft.working = None;
    Ok(changed)
}

fn different(
    bytes: &[u8],
    change: &readback::Changed,
    ranges: &[Range<usize>],
) -> bool {
    change
        .edits
        .iter()
        .zip(ranges)
        .any(|(patch, range)| bytes[range.clone()] != *patch.text.as_bytes())
}

pub(super) fn unchanged(
    bytes: &[u8],
    change: &readback::Changed,
) -> Result<bool, Error> {
    Ok(!different(bytes, change, &validate(bytes, change)?))
}

pub(super) fn matches(
    bytes: &[u8],
    change: Option<&readback::Changed>,
    at: usize,
    found: &[u8],
) -> Result<bool, Error> {
    let end = at.checked_add(found.len()).ok_or(Error::Invalid)?;
    let Some(expected) = bytes.get(at..end) else { return Err(Error::Invalid) };
    let Some(change) = change else { return Ok(expected == found) };
    let mut cursor = at;
    for (patch, range) in change.edits.iter().zip(validate(bytes, change)?) {
        let (from, to) = (range.start.max(at), range.end.min(end));
        if from >= to {
            continue;
        }
        if bytes[cursor..from] != found[cursor - at..from - at] {
            return Ok(false);
        }
        let patch =
            &patch.text.as_bytes()[from - range.start..to - range.start];
        if patch != &found[from - at..to - at] {
            return Ok(false);
        }
        cursor = to;
    }
    Ok(bytes[cursor..end] == found[cursor - at..])
}

impl Buffers {
    fn corrections(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        let (h, expected, before) = self.on(rd, |d| {
            d.tree
                .as_ref()
                .map(|tree| (d.h, tree.head, d.generation))
                .ok_or(Error::Denied)
        })??;
        let change = readback::Call(&mut ctx, h).changed(expected)?;
        let tree = history::Call(&mut ctx, h).tree()?;
        self.on(rd, |draft| corrected(draft, before, tree, change))?
    }

    pub(super) fn canonical(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let changed = self.corrections(ctx, rd).inspect_err(|_| {
            let _ = self.on(rd, |draft| draft.stale = true);
        })?;
        if changed {
            ctx.changed(rd, reovim_kernel_interface::Kind::Modify)?;
        }
        Ok(())
    }
}

fn pending_corrections(
    draft: &Draft,
    expected: u64,
) -> Result<readback::Changed, Error> {
    let (before, change) = draft.corrections.as_ref().ok_or(Error::Stale)?;
    if expected != *before {
        return Err(Error::Stale);
    }
    if draft.generation != change.revision {
        return Err(Error::Stale);
    }
    Ok(change.clone())
}

impl readback::Api for Buffers {
    fn changed(
        &self,
        _: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<readback::Changed, Error> {
        if expected == 0 {
            return Err(Error::Invalid);
        }
        self.on(rd, |draft| pending_corrections(draft, expected))?
    }
}

#[cfg(test)]
mod tests;
