//! What is pending as the stretches it changed, each once.
//!
//! A block's `c` takes a column from many wide rows, and Escape puts the
//! letters there: two batches that each pass over nearly all of the
//! text. One behind the other they are more than a draft keeps, and the
//! first would become an undo step without the second.
use alloc::{string::String, vec::Vec};
use core::ops::Range;

use super::{Draft, EDITS, PENDING_BYTES, text};

/// The most text one edit of a call declares.
const PART: usize = 1 << 20;

/// Where a stretch stood in the text the server has, and where it stands.
#[derive(Debug, PartialEq, Eq)]
struct Stretch {
    old: Range<usize>,
    new: Range<usize>,
}

/// `at`, a place before the next stretch after `above`, in the text the
/// server has. A place in `above` counts as its end.
fn before(above: Option<&Stretch>, at: usize) -> usize {
    above.map_or(at, |above| at.saturating_sub(above.new.end) + above.old.end)
}

/// Take in one more edit; stretches it touches become one with it.
fn take(all: &mut Vec<Stretch>, edit: &text::Edit) -> Option<()> {
    let at = usize::try_from(edit.at).ok()?;
    let len = usize::try_from(edit.len).ok()?;
    let (end, put) = (at.checked_add(len)?, edit.text.len());
    let first = all.partition_point(|one| one.new.end < at);
    let past = all.partition_point(|one| one.new.start <= end);
    let mut one = Stretch {
        old: before(all[..first].last(), at)..before(all[..past].last(), end),
        new: at..end,
    };
    if let [top, ..] = &all[first..past]
        && top.new.start <= at
    {
        (one.old.start, one.new.start) = (top.old.start, top.new.start);
    }
    if let [.., low] = &all[first..past]
        && low.new.end >= end
    {
        (one.old.end, one.new.end) = (low.old.end, low.new.end);
    }
    one.new.end = one.new.end - len + put;
    for below in &mut all[past..] {
        below.new = below.new.start - len + put..below.new.end - len + put;
    }
    all.splice(first..past, [one]);
    Some(())
}

/// The text of `one` in parts a call can carry, in the order they land.
fn parts(one: &Stretch, bytes: &[u8]) -> Option<Vec<text::Edit>> {
    let mut rest = core::str::from_utf8(bytes.get(one.new.clone())?).ok()?;
    let (mut at, mut len) = (one.old.start, one.old.len());
    let mut parts = Vec::new();
    while !rest.is_empty() || parts.is_empty() {
        let (part, after) = rest.split_at(rest.floor_char_boundary(PART));
        let text = String::from(part);
        parts.push(text::Edit { at: at as u64, len: len as u64, text });
        (at, len, rest) = (at + part.len(), 0, after);
    }
    Some(parts)
}

/// The stretches of `bytes` as edits of the text the server has, from the
/// bottom up: none moves the place of another.
fn landing(all: &[Stretch], bytes: &[u8]) -> Option<Vec<text::Edit>> {
    let each: Option<Vec<_>> =
        all.iter().rev().map(|one| parts(one, bytes)).collect();
    Some(each?.concat())
}

impl Draft {
    /// What is pending with `edits` behind it, folded, where it is too
    /// much for the draft otherwise and fits so. Letters typed one by one
    /// past the most edits still begin a new step, and a draft that is
    /// behind sends nothing more.
    pub(super) fn folded(
        &self,
        edits: &[text::Edit],
    ) -> Option<Vec<text::Edit>> {
        let bytes = edits.iter().map(|edit| edit.text.len()).sum();
        let typed = edits.len() == 1 && !self.over_budget(0, bytes);
        if typed
            || self.stale.is_some()
            || self.pending.is_empty()
            || self.paging.is_some()
            || !self.over_budget(edits.len(), bytes)
        {
            return None;
        }
        let mut all = Vec::new();
        self.pending.iter().chain(edits).try_for_each(|e| take(&mut all, e))?;
        if all.iter().map(|one| one.new.len()).sum::<usize>() > PENDING_BYTES {
            return None;
        }
        let (next, _) = self.edited_bytes(edits).ok()?;
        landing(&all, &next).filter(|folded| folded.len() <= EDITS)
    }
}

#[cfg(test)]
mod tests;
