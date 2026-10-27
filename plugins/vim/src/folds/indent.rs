//! Incremental indentation discovery over retained source-line metadata.

mod index;
mod scan;

use super::{Candidate, Closed};
use crate::{Edit, counted};
use alloc::{collections::BTreeMap, vec::Vec};
pub(super) use index::Index;
use reovim_kernel_interface::Error;
use scan::{Scan, Settings};

const MAX_LINES: usize = 262_144;
const MAX_UNITS: usize = 4096;
const MAX_BYTES: usize = 64 * 1024;
const MAX_QUERIES: usize = 128;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Spent {
    pub units: usize,
    pub bytes: usize,
    pub queries: usize,
}

impl Spent {
    const fn available(self, query: bool) -> bool {
        let reserve = if query { 192 } else { 1 };
        self.units + reserve <= MAX_UNITS
            && self.bytes < MAX_BYTES
            && (!query || self.queries + 4 <= MAX_QUERIES)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Scan,
    Back,
    Forward,
    Left,
    Right,
    Allocate,
    Leaves,
    Branches,
    Points,
    Carry,
    Seeds,
    Query,
    Cold,
    Done,
    Disabled,
}

#[derive(Clone, Debug)]
struct Start {
    byte: usize,
    line: usize,
    marker: usize,
    depth: usize,
}

#[derive(Clone, Debug)]
pub(super) struct Work {
    index: Index,
    settings: Settings,
    scan: Scan,
    phase: Phase,
    full: bool,
    old_count: usize,
    old_first: usize,
    old_end: usize,
    first: usize,
    end: usize,
    cursor: usize,
    parent: usize,
    neighbour: u8,
    depth: u8,
    byte: usize,
    delta: i64,
    line_delta: i64,
    old: Vec<Candidate>,
    found: BTreeMap<(u64, u64), Candidate>,
    seeds: Vec<usize>,
    stack: Vec<Start>,
    owed: Spent,
}

impl Work {
    pub fn new(
        cache: Option<Index>,
        text: &str,
        edit: Option<&Edit>,
        options: &reovim_client_api::chrome::view_options::Values,
        old: Vec<Candidate>,
    ) -> Self {
        let tabstop = counted(options.tabstop);
        let settings = Settings {
            tabstop,
            shiftwidth: if options.shiftwidth == 0 {
                tabstop
            } else {
                counted(options.shiftwidth)
            },
            ignore: options.foldignore.clone(),
        };
        let full = cache.is_none() || edit.is_none();
        let index = cache.unwrap_or_default();
        let old_count = index.lines.len();
        let mut owed = Spent::default();
        let (first, end, from, to, delta) =
            edit_span(&index, text, edit.filter(|_| !full), &mut owed);
        Self {
            index,
            settings,
            scan: Scan::new(from, to),
            phase: Phase::Scan,
            full,
            old_count,
            old_first: first,
            old_end: end,
            first,
            end,
            cursor: 0,
            parent: 0,
            neighbour: 0,
            depth: 1,
            byte: 0,
            delta,
            line_delta: 0,
            old,
            found: BTreeMap::new(),
            seeds: Vec::new(),
            stack: Vec::new(),
            owed,
        }
    }

    pub const fn done(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Disabled)
    }

    pub const fn disabled(&self) -> bool {
        matches!(self.phase, Phase::Disabled)
    }

    pub fn finish(self) -> (Index, Vec<Candidate>) {
        let mut found: Vec<_> = self.found.into_values().collect();
        found.sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
        (self.index, found)
    }
}

fn edit_span(
    index: &Index,
    text: &str,
    edit: Option<&Edit>,
    spent: &mut Spent,
) -> (usize, usize, usize, usize, i64) {
    let Some(edit) = edit else {
        return (0, index.lines.len(), 0, text.len(), 0);
    };
    let first = index::line_at(index, counted(edit.at), &mut spent.units);
    let end = index::line_at(
        index,
        counted(edit.at).saturating_add(counted(edit.len)),
        &mut spent.units,
    ) + 1;
    let from = index::prefix(index, first, &mut spent.units);
    let old_to = index::prefix(index, end, &mut spent.units);
    let delta = i64::try_from(edit.text.len()).expect("bounded fold edit")
        - i64::try_from(counted(edit.len)).expect("bounded fold edit");
    spent.queries += 4;
    (first, end, from, shifted(old_to, delta).min(text.len()), delta)
}

fn step(work: &mut Work, text: &str, spent: &mut Spent) -> Result<(), Error> {
    spent.units += 1;
    match work.phase {
        Phase::Scan => scan_step(work, text, spent),
        Phase::Back => expand_back(work),
        Phase::Forward => expand_forward(work),
        Phase::Left => resolve_left(work),
        Phase::Right => resolve_right(work),
        Phase::Allocate => allocate(work),
        Phase::Leaves => leaves(work),
        Phase::Branches => branches(work),
        Phase::Points => points(work),
        Phase::Carry => carry(work)?,
        Phase::Seeds => seeds(work),
        Phase::Query => query(work, spent)?,
        Phase::Cold => cold(work)?,
        Phase::Done | Phase::Disabled => (),
    }
    Ok(())
}

fn scan_step(work: &mut Work, text: &str, spent: &mut Spent) {
    if work.scan.at < work.scan.end {
        let at = work.scan.at;
        work.scan.step(text, &work.settings, (MAX_BYTES - spent.bytes).min(16));
        spent.bytes += work.scan.at - at;
        let retained = work.old_count - (work.old_end - work.old_first);
        if work.scan.lines.len() + retained > MAX_LINES {
            work.phase = Phase::Disabled;
        }
        return;
    }
    work.scan.finish(text.is_empty());
    let replacement = core::mem::take(&mut work.scan.lines);
    work.end = work.first + replacement.len();
    work.line_delta = i64::try_from(replacement.len())
        .expect("bounded line count")
        - i64::try_from(work.old_end - work.old_first)
            .expect("bounded line count");
    work.index.lines.splice(work.old_first..work.old_end, replacement);
    if work.index.lines.len() > MAX_LINES {
        work.phase = Phase::Disabled;
        return;
    }
    work.phase = Phase::Back;
}

fn expand_back(work: &mut Work) {
    if work.first > 0 && work.index.lines[work.first - 1].raw.is_none() {
        work.first -= 1;
        return;
    }
    work.phase = Phase::Forward;
}

fn expand_forward(work: &mut Work) {
    if work.end < work.index.lines.len()
        && work.index.lines[work.end].raw.is_none()
    {
        work.end += 1;
        return;
    }
    work.cursor = work.first;
    work.neighbour = work
        .first
        .checked_sub(1)
        .and_then(|at| work.index.lines[at].raw)
        .unwrap_or(0);
    work.phase = Phase::Left;
}

fn resolve_left(work: &mut Work) {
    if work.cursor == work.end {
        work.cursor = work.end;
        work.neighbour = work
            .index
            .lines
            .get(work.end)
            .and_then(|line| line.raw)
            .unwrap_or(0);
        work.phase = Phase::Right;
        return;
    }
    let line = &mut work.index.lines[work.cursor];
    work.neighbour = line.raw.unwrap_or(work.neighbour);
    line.level = work.neighbour;
    work.cursor += 1;
}

fn resolve_right(work: &mut Work) {
    if work.cursor == work.first {
        work.phase = Phase::Allocate;
        return;
    }
    work.cursor -= 1;
    let line = &mut work.index.lines[work.cursor];
    work.neighbour = line.raw.unwrap_or(work.neighbour);
    line.level = line.level.min(work.neighbour);
}

fn allocate(work: &mut Work) {
    work.cursor = 0;
    work.parent = 0;
    if work.full || work.old_count != work.index.lines.len() {
        work.index.allocate();
        work.phase = Phase::Leaves;
    } else {
        work.cursor = work.first;
        work.phase = Phase::Points;
    }
}

fn leaves(work: &mut Work) {
    if work.cursor == work.index.lines.len() {
        work.cursor = work.index.allocated() - 1;
        work.phase = Phase::Branches;
        return;
    }
    work.index.leaf(work.cursor);
    work.cursor += 1;
}

fn branches(work: &mut Work) {
    if work.cursor == 0 {
        index_done(work);
        return;
    }
    work.index.parent(work.cursor);
    work.cursor -= 1;
}

fn points(work: &mut Work) {
    if work.parent > 0 {
        work.index.parent(work.parent);
        work.parent /= 2;
        return;
    }
    if work.cursor == work.end {
        index_done(work);
        return;
    }
    work.index.leaf(work.cursor);
    work.parent = work.index.point_start(work.cursor) / 2;
    work.cursor += 1;
}

const fn index_done(work: &mut Work) {
    work.cursor = 0;
    work.byte = 0;
    work.phase = if work.full { Phase::Cold } else { Phase::Carry };
}

fn carry(work: &mut Work) -> Result<(), Error> {
    if work.cursor == work.old.len() {
        work.cursor = work.first.saturating_sub(1);
        work.neighbour = u8::MAX;
        work.phase = Phase::Seeds;
        return Ok(());
    }
    let mut old = work.old[work.cursor].clone();
    work.cursor += 1;
    let from = work.first.saturating_sub(1) as u64;
    let to = shifted(work.end, -work.line_delta).saturating_add(1) as u64;
    if old.range.line < to && old.range.line + old.range.lines > from {
        return Ok(());
    }
    if old.range.line >= work.old_end as u64 {
        old.marker = shifted(old.marker, work.delta);
        old.range.from = shifted(counted(old.range.from), work.delta) as u64;
        old.range.to = shifted(counted(old.range.to), work.delta) as u64;
        old.range.line =
            shifted(counted(old.range.line), work.line_delta) as u64;
    }
    emit(&mut work.found, old)
}

fn seeds(work: &mut Work) {
    let stop = work.end.saturating_add(1).min(work.index.lines.len());
    if work.cursor == stop {
        work.seeds.sort_unstable();
        work.seeds.dedup();
        work.cursor = 0;
        work.depth = 1;
        work.phase = Phase::Query;
        return;
    }
    let level = work.index.lines[work.cursor].level;
    if level != work.neighbour || work.cursor + 1 == stop {
        work.seeds.push(work.cursor);
        if work.cursor > work.first.saturating_sub(1) {
            work.seeds.push(work.cursor - 1);
        }
    }
    work.neighbour = level;
    work.cursor += 1;
}

fn query(work: &mut Work, spent: &mut Spent) -> Result<(), Error> {
    let Some(&line) = work.seeds.get(work.cursor) else {
        work.phase = Phase::Done;
        return Ok(());
    };
    if work.depth > work.index.lines[line].level {
        work.cursor += 1;
        work.depth = 1;
        return Ok(());
    }
    let from =
        index::lower(&work.index, line, work.depth, true, &mut spent.units)
            .map_or(0, |at| at + 1);
    let to =
        index::lower(&work.index, line, work.depth, false, &mut spent.units)
            .unwrap_or(work.index.lines.len());
    let start = index::prefix(&work.index, from, &mut spent.units);
    let end = index::prefix(&work.index, to, &mut spent.units);
    spent.queries += 4;
    let depth = usize::from(work.depth);
    work.depth += 1;
    emit(
        &mut work.found,
        Candidate {
            marker: start + work.index.lines[from].indent,
            depth,
            range: Closed {
                from: start as u64,
                to: end as u64,
                line: from as u64,
                lines: (to - from) as u64,
            },
        },
    )
}

fn cold(work: &mut Work) -> Result<(), Error> {
    let level = work.index.lines.get(work.cursor).map_or(0, |v| v.level);
    if work.stack.len() > usize::from(level) {
        let start = work.stack.pop().expect("open indentation level");
        return emit(
            &mut work.found,
            Candidate {
                marker: start.marker,
                depth: start.depth,
                range: Closed {
                    from: start.byte as u64,
                    to: work.byte as u64,
                    line: start.line as u64,
                    lines: (work.cursor - start.line) as u64,
                },
            },
        );
    }
    if work.stack.len() < usize::from(level) {
        work.stack.push(Start {
            byte: work.byte,
            line: work.cursor,
            marker: work.byte + work.index.lines[work.cursor].indent,
            depth: work.stack.len() + 1,
        });
        return Ok(());
    }
    let Some(line) = work.index.lines.get(work.cursor) else {
        work.phase = Phase::Done;
        return Ok(());
    };
    work.byte += line.len;
    work.cursor += 1;
    Ok(())
}

fn emit(
    found: &mut BTreeMap<(u64, u64), Candidate>,
    value: Candidate,
) -> Result<(), Error> {
    if value.range.lines < 2 {
        return Ok(());
    }
    let key = (value.range.from, value.range.to);
    if found.get(&key).is_some_and(|old| old.depth >= value.depth) {
        return Ok(());
    }
    if found.len() >= super::MAX_FOLDS && !found.contains_key(&key) {
        return Err(Error::NoSpace);
    }
    found.insert(key, value);
    Ok(())
}

fn shifted(at: usize, delta: i64) -> usize {
    at.saturating_add_signed(
        isize::try_from(delta).expect("bounded fold shift"),
    )
}

pub(super) fn advance(
    work: &mut Work,
    text: &str,
) -> Result<Spent, (Error, Spent)> {
    let mut spent = core::mem::take(&mut work.owed);
    while spent.available(work.phase == Phase::Query)
        && !matches!(work.phase, Phase::Done | Phase::Disabled)
    {
        if let Err(error) = step(work, text, &mut spent) {
            return Err((error, spent));
        }
    }
    Ok(spent)
}
