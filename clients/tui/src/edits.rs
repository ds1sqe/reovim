//! Shifted provisional markers can hide a replacement character. Protect
//! the changed logical lines until this window gets a settled answer.

use alloc::{collections::BTreeMap, vec::Vec};
use core::ops::Range;
use reovim_client_api::looks;
use reovim_kernel_interface::{Calls, Event, Handle, Kind, Rd};

use crate::Tui;

#[cfg(test)]
mod tests;

struct Change {
    from: u64,
    old_end: u64,
    new_end: u64,
}

impl Change {
    // The draft publishes a generation, not a splice. Compare once at
    // text readback, using byte slices until we have line boundaries.
    fn between(old: &[u8], new: &[u8]) -> Option<Self> {
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        if prefix == old.len() && prefix == new.len() {
            return None;
        }
        let newline = |&b: &u8| b == b'\n';
        let head = match (old.get(prefix), new.get(prefix)) {
            // A complete last line can acquire a newline when copied below.
            (None, Some(&b'\n')) | (Some(&b'\n'), None) => prefix,
            _ => new[..prefix].iter().rposition(newline).map_or(0, |i| i + 1),
        };
        // Matching lines may overlap in the shorter text. A paste above
        // or below gives the same bytes, so protect all possible copies.
        let tail: usize = old
            .split_inclusive(newline)
            .rev()
            .zip(new.split_inclusive(newline).rev())
            .take_while(|(a, b)| a == b)
            .map(|(line, _)| line.len())
            .sum();
        let shorter = old.len().min(new.len());
        let from = head.min(shorter - tail);
        let tail = tail.min(shorter - head);
        Some(Self {
            from: from as u64,
            old_end: (old.len() - tail) as u64,
            new_end: (new.len() - tail) as u64,
        })
    }

    fn shift(&self, ranges: &mut Vec<Range<u64>>) {
        let first = ranges.partition_point(|r| r.end < self.from);
        let last = ranges.partition_point(|r| r.start <= self.old_end);
        let mut changed = self.from..self.new_end;
        for r in ranges.drain(first..last) {
            changed.start = changed.start.min(r.start);
            changed.end = self.new_end + r.end.saturating_sub(self.old_end);
        }
        for r in &mut ranges[first..] {
            r.start = self.new_end + (r.start - self.old_end);
            r.end = self.new_end + (r.end - self.old_end);
        }
        if !changed.is_empty() {
            ranges.insert(first, changed);
        }
        bound(ranges);
    }
}

const INTERVALS: usize = 256;

// Long streams of disjoint edits cannot grow a window's state indefinitely.
// Under pressure leave a larger interval plain until exact looks arrive.
fn bound(ranges: &mut Vec<Range<u64>>) {
    if ranges.len() > INTERVALS {
        ranges[0].end = ranges[ranges.len() - 1].end;
        ranges.truncate(1);
    }
}

#[derive(Clone, Default)]
struct Pending {
    ranges: Vec<Range<u64>>,
    reported: bool,
}

/// Intervals awaiting a settled reply from each provider in one pane.
#[derive(Clone, Default)]
pub struct Lines(BTreeMap<Rd, Pending>);

impl Lines {
    fn changed(&mut self, edit: &Change, providers: &[(Rd, Handle)]) {
        self.0.retain(|rd, _| providers.iter().any(|(p, _)| rd == p));
        for &(rd, _) in providers {
            edit.shift(&mut self.0.entry(rd).or_default().ranges);
        }
    }

    // Only a painted, settled reply can lift this window's guard. Other
    // layout queries may cover a different range and need the same clips.
    pub(super) fn present(
        &mut self,
        rd: Rd,
        painted: Option<&looks::Range>,
        mut answer: looks::Runs,
    ) -> (looks::Runs, bool) {
        let Some(pending) = self.0.get_mut(&rd) else {
            return (answer, false);
        };
        if let Some(range) = painted.filter(|_| answer.settled) {
            settled(&mut pending.ranges, range);
            pending.reported = false;
        }
        if answer.settled || pending.ranges.is_empty() {
            return (answer, false);
        }
        let (items, full) = visible(&answer.items, &pending.ranges);
        answer.items = items;
        let report = full && !pending.reported;
        pending.reported |= full;
        (answer, report)
    }
}

fn visible(
    items: &[looks::Look],
    ranges: &[Range<u64>],
) -> (Vec<looks::Look>, bool) {
    // The API allows 4,096 runs. Give each following run a slot, even
    // if many earlier ones cross all the changed lines.
    let mut out = Vec::with_capacity(items.len());
    let mut full = false;
    for (i, item) in items.iter().enumerate() {
        let limit = 4096 + INTERVALS - (items.len() - i - 1);
        let first = ranges.partition_point(|r| r.end <= item.from);
        let last = ranges.partition_point(|r| r.start < item.to);
        if first >= last {
            out.push(item.clone());
            continue;
        }
        let over = &ranges[first..last];
        let count = over.len() + 1
            - usize::from(over[0].start <= item.from)
            - usize::from(over[over.len() - 1].end >= item.to);
        if out.len() + count > limit {
            full = true;
            continue;
        }
        let mut from = item.from;
        for range in over {
            push(&mut out, item, from, range.start);
            from = range.end;
        }
        push(&mut out, item, from, item.to);
    }
    (out, full)
}

fn push(out: &mut Vec<looks::Look>, item: &looks::Look, from: u64, to: u64) {
    if from < to {
        out.push(looks::Look { from, to, ..item.clone() });
    }
}

fn settled(ranges: &mut Vec<Range<u64>>, range: &looks::Range) {
    let mut remaining = Vec::new();
    for old in ranges.drain(..) {
        if old.start < range.from {
            remaining.push(old.start..old.end.min(range.from));
        }
        if old.end > range.to {
            remaining.push(old.start.max(range.to)..old.end);
        }
    }
    bound(&mut remaining);
    *ranges = remaining;
}

// Closing the last window releases its text subscription. Only the source
// intervals of the current revision need to survive a return to the draft.
#[derive(Default)]
pub struct Drafts(BTreeMap<Rd, (u64, Lines)>);

impl Drafts {
    fn changed(
        &mut self,
        draft: Rd,
        previous: Option<u64>,
        generation: u64,
        edit: &Change,
        providers: &[(Rd, Handle)],
    ) {
        let mut lines = self
            .0
            .remove(&draft)
            .filter(|(old, _)| Some(*old) == previous)
            .map(|(_, lines)| lines)
            .unwrap_or_default();
        lines.changed(edit, providers);
        lines.0.retain(|_, pending| !pending.ranges.is_empty());
        if !lines.0.is_empty() {
            self.0.insert(draft, (generation, lines));
        }
    }

    fn settled(
        &mut self,
        draft: Rd,
        generation: u64,
        provider: Rd,
        range: &looks::Range,
    ) {
        let Some((old, lines)) = self.0.get_mut(&draft) else { return };
        if *old != generation {
            return;
        }
        let Some(pending) = lines.0.get_mut(&provider) else { return };
        settled(&mut pending.ranges, range);
        if pending.ranges.is_empty() {
            lines.0.remove(&provider);
        }
        if lines.0.is_empty() {
            self.0.remove(&draft);
        }
    }

    pub(super) fn retire(&mut self, ctx: &dyn Calls, events: &[Event]) {
        if self.0.is_empty() {
            return;
        }
        for rd in events.iter().filter_map(|event| match event.kind {
            Kind::Gone => Some(event.rd),
            Kind::Delete => event.child,
            _ => None,
        }) {
            self.0.remove(&rd);
        }
        if events.iter().any(|e| e.kind == Kind::Overflow) {
            self.0.retain(|rd, _| reovim_sdk::ops::info(ctx, *rd).is_ok());
        }
    }
}

// Settlement in one window must not clear another window's copy.
#[derive(Default)]
pub struct Window {
    source: Option<(Rd, Option<u64>)>,
    pub lines: Lines,
}

impl Window {
    pub(super) fn switch(&mut self, draft: Rd) {
        if self.source.is_some_and(|(over, _)| over != draft) {
            *self = Self::default();
        }
    }

    pub(super) fn show(
        &mut self,
        draft: Rd,
        generation: Option<u64>,
        drafts: &mut Drafts,
    ) {
        let source = Some((draft, generation));
        if self.source == source {
            return;
        }
        self.source = source;
        self.lines = Lines::default();
        let Some((old, lines)) = drafts.0.get(&draft) else { return };
        if Some(*old) == generation {
            self.lines = lines.clone();
        } else {
            drafts.0.remove(&draft);
        }
    }
}

impl Tui {
    pub(super) fn changed_lines(
        &self,
        text: &str,
        generation: Option<u64>,
    ) -> bool {
        let Some(laid) = &self.laid else { return false };
        let Some(edit) = Change::between(laid.text.as_bytes(), text.as_bytes())
        else {
            return false;
        };
        if let Some(next) = generation {
            self.changes.borrow_mut().changed(
                laid.rd,
                laid.generation,
                next,
                &edit,
                &laid.looks,
            );
        }
        let panes = self.panes.values().chain(core::iter::once(&self.pane));
        for pane in panes.filter(|pane| {
            pane.layout.edits.borrow().source
                == Some((laid.rd, laid.generation))
        }) {
            let mut window = pane.layout.edits.borrow_mut();
            window.lines.changed(&edit, &laid.looks);
            window.source = Some((laid.rd, generation));
        }
        true
    }

    pub(super) fn settle_changes(
        &self,
        provider: Rd,
        range: &looks::Range,
        ready: bool,
    ) {
        let Some(laid) = &self.laid else { return };
        let Some(generation) = laid.generation else { return };
        if !ready || self.changes.borrow().0.is_empty() {
            return;
        }
        let mut range = range.clone();
        // The painted range may omit a complete line's final LF.
        if laid.text.as_bytes().get(crate::at_of(range.to)) == Some(&b'\n') {
            range.to += 1;
        }
        self.changes
            .borrow_mut()
            .settled(laid.rd, generation, provider, &range);
    }
}
