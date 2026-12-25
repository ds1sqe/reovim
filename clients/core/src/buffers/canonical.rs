//! Bounded post-flush corrections have their own visible-generation tokens.

use alloc::vec::Vec;
use core::ops::Range;

use reovim_kernel_interface::Error;
use reovim_text_api::{history, pages, readback, text};

use super::{Box, Buffers, Calls, Draft, Rc, Rd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Geometry {
    pub origin: u64,
    pub length: u64,
    pub stride: Option<u32>,
}

impl Geometry {
    pub(super) fn of(draft: &Draft) -> Self {
        Self {
            origin: draft.origin(),
            length: draft.length(),
            stride: draft.paging.as_ref().map(|page| page.shape.stride),
        }
    }
}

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
    geometry: Geometry,
    change: &readback::Changed,
) -> Result<Vec<Range<usize>>, Error> {
    if change.length != geometry.length || change.revision == 0 {
        return Err(Error::Invalid);
    }
    if change.edits.len() > 256 {
        return Err(Error::NoSpace);
    }
    let (mut previous, mut total) = (0, 0_usize);
    let mut ranges = Vec::new();
    for patch in &change.edits {
        let end = patch
            .at
            .checked_add(patch.text.len() as u64)
            .ok_or(Error::Invalid)?;
        if end > geometry.length {
            return Err(Error::Invalid);
        }
        let local =
            patch.at.checked_sub(geometry.origin).ok_or(Error::Invalid)?;
        let from = index(local)?;
        let to = from.checked_add(patch.text.len()).ok_or(Error::Invalid)?;
        if from < previous || !boundary(bytes, from) || !boundary(bytes, to) {
            return Err(Error::Invalid);
        }
        fixed_patch(geometry, patch)?;
        total = total.checked_add(patch.text.len()).ok_or(Error::NoSpace)?;
        if total > 65_536 {
            return Err(Error::NoSpace);
        }
        previous = to;
        ranges.push(from..to);
    }
    Ok(ranges)
}

fn fixed_patch(
    geometry: Geometry,
    patch: &readback::Patch,
) -> Result<(), Error> {
    let Some(stride) = geometry.stride else { return Ok(()) };
    let stride = u64::from(stride);
    if !patch.text.bytes().enumerate().all(|(index, byte)| {
        let last = (patch.at + index as u64) % stride == stride - 1;
        (byte == b'\n') == last
    }) {
        return Err(Error::Invalid);
    }
    Ok(())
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
    let geometry = Geometry::of(draft);
    let after = before.checked_add(1).ok_or(Error::NoSpace)?;
    let changed = put(&mut draft.bytes, geometry, &change)?;
    let generation = if changed { after } else { before };
    draft.generation = generation;
    change.revision = generation;
    draft.corrections = Some(Box::new((before, change)));
    draft.tree = Some(tree);
    draft.pending.clear();
    draft.working = None;
    Ok(changed)
}

/// Write `change` into `bytes`, and whether that made them another text.
pub(super) fn put(
    bytes: &mut Rc<Vec<u8>>,
    geometry: Geometry,
    change: &readback::Changed,
) -> Result<bool, Error> {
    let ranges = validate(bytes, geometry, change)?;
    if !different(bytes, change, &ranges) {
        return Ok(false);
    }
    let bytes = Rc::make_mut(bytes);
    for (patch, range) in change.edits.iter().zip(ranges) {
        bytes[range].copy_from_slice(patch.text.as_bytes());
    }
    Ok(true)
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
    geometry: Geometry,
    change: &readback::Changed,
) -> Result<bool, Error> {
    Ok(!different(bytes, change, &validate(bytes, geometry, change)?))
}

pub(super) fn matches(
    bytes: &[u8],
    geometry: Geometry,
    change: Option<&readback::Changed>,
    at: usize,
    found: &[u8],
) -> Result<bool, Error> {
    let end = at.checked_add(found.len()).ok_or(Error::Invalid)?;
    let Some(expected) = bytes.get(at..end) else { return Err(Error::Invalid) };
    let Some(change) = change else { return Ok(expected == found) };
    let mut cursor = at;
    for (patch, range) in
        change.edits.iter().zip(validate(bytes, geometry, change)?)
    {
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
        let mut tree = history::Call(&mut ctx, h).tree()?;
        let paging = self.on(rd, |draft| draft.paging.is_some())?;
        let shape = shape_after(&mut ctx, h, paging, &mut tree)?;
        self.on(rd, |draft| {
            corrected_shape(draft, before, tree, change, shape)
        })?
    }

    pub(super) fn canonical(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let changed = self.corrections(ctx, rd).inspect_err(|error| {
            // No answer says nothing of the edits of others.
            let theirs = *error != Error::Busy;
            let _ = self.on(rd, |draft| draft.mark_conflict(theirs));
        })?;
        if changed {
            ctx.changed(rd, reovim_kernel_interface::Kind::Modify)?;
        }
        Ok(())
    }
}

fn shape_after(
    ctx: &mut &dyn Calls,
    h: reovim_kernel_interface::Handle,
    enabled: bool,
    tree: &mut history::Tree,
) -> Result<Option<pages::Shape>, Error> {
    if !enabled {
        return Ok(None);
    }
    let shape = pages::Call(ctx, h).snapshot()?;
    let fenced = history::Call(ctx, h).tree()?;
    if fenced.head != tree.head {
        return Err(Error::Stale);
    }
    *tree = fenced;
    Ok(Some(shape))
}

pub(super) fn corrected_shape(
    draft: &mut Draft,
    before: u64,
    tree: history::Tree,
    change: readback::Changed,
    shape: Option<pages::Shape>,
) -> Result<bool, Error> {
    super::paging::same_shape(draft, shape.as_ref())?;
    let changed = corrected(draft, before, tree, change)?;
    if let (Some(page), Some(shape)) = (&mut draft.paging, shape) {
        page.shape = shape;
    }
    Ok(changed)
}

fn pending_corrections(
    draft: &Draft,
    expected: u64,
) -> Result<readback::Changed, Error> {
    let (before, change) = draft.corrections.as_deref().ok_or(Error::Stale)?;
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
