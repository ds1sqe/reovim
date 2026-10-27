//! Window fold snapshots and the shared source viewport around summaries.

use alloc::vec::Vec;
use reovim_client_api::{NONE, chrome::regions, folds};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, decode, ops};

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub source: Rd,
    pub revision: folds::Revision,
    pub items: Vec<folds::Closed>,
    pub candidates: Vec<folds::Fold>,
    pub pending: bool,
}

impl Snapshot {
    pub fn validate(&self, ctx: &dyn Calls) -> Result<(), Error> {
        if self.source == NONE {
            return Ok(());
        }
        let h = ctx.open(self.source, Rights::READ)?;
        let answer = folds::Call(&mut &*ctx, h).revision();
        ops::close(ctx, h)?;
        if answer? != self.revision {
            return Err(Error::Stale);
        }
        Ok(())
    }
}

pub fn read(
    ctx: &dyn Calls,
    window: Rd,
    over: Rd,
    head: u64,
    text: Option<&str>,
) -> Result<Snapshot, Error> {
    let mut snapshot = Snapshot {
        source: NONE,
        revision: folds::Revision { over, head, generation: 0 },
        items: Vec::new(),
        candidates: Vec::new(),
        pending: false,
    };
    let Some(text) = text else { return Ok(snapshot) };
    let context: regions::Context =
        decode(&ops::bytes(ctx, cell::resolve(ctx, window, "context")?)?)?;
    if context.folds == NONE
        || !ops::info(ctx, over)?
            .apis
            .contains(&reovim_client_api::draft::hash())
    {
        return Ok(snapshot);
    }
    snapshot.source = context.folds;
    let h = ctx.open(context.folds, Rights::READ)?;
    let result = query(ctx, h, &mut snapshot, text);
    ops::close(ctx, h)?;
    result?;
    Ok(snapshot)
}

fn query(
    ctx: &dyn Calls,
    h: reovim_kernel_interface::Handle,
    snapshot: &mut Snapshot,
    text: &str,
) -> Result<(), Error> {
    let mut call = folds::Call(&mut &*ctx, h);
    let revision = call.revision()?;
    if revision.over != snapshot.revision.over
        || revision.head != snapshot.revision.head
    {
        return Err(Error::Stale);
    }
    let request = folds::Query {
        over: revision.over,
        head: revision.head,
        generation: revision.generation,
        from: 0,
        to: text.len() as u64,
    };
    let candidates = match call.candidates(request.clone()) {
        Ok(candidates) => candidates,
        Err(Error::Busy) => {
            let closed = call.closed(request)?;
            if !closed.is_empty() {
                return Err(Error::Busy);
            }
            snapshot.pending = true;
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    let ranges: Vec<_> = candidates.iter().map(|v| v.range.clone()).collect();
    validate(text, &ranges)?;
    if candidates.iter().any(|v| v.level == 0 || v.level > 4096) {
        return Err(Error::Invalid);
    }
    snapshot.revision = revision;
    snapshot.items = candidates
        .iter()
        .filter(|v| v.closed)
        .map(|v| v.range.clone())
        .collect();
    snapshot.candidates = candidates;
    if call.revision()? != snapshot.revision {
        return Err(Error::Stale);
    }
    Ok(())
}

fn validate(text: &str, items: &[folds::Closed]) -> Result<(), Error> {
    if items.is_empty() {
        return Ok(());
    }
    let mut starts: Vec<_> =
        text.match_indices('\n').map(|(at, _)| (at + 1) as u64).collect();
    starts.insert(0, 0);
    let mut previous = None;
    let mut ends = Vec::new();
    for fold in items {
        valid_interval(text, &starts, fold)?;
        let key = (fold.from, core::cmp::Reverse(fold.to));
        if previous.is_some_and(|previous| previous >= key) {
            return Err(Error::Invalid);
        }
        while ends.last().is_some_and(|end| *end <= fold.from) {
            ends.pop();
        }
        if ends.last().is_some_and(|end| fold.to > *end) {
            return Err(Error::Invalid);
        }
        ends.push(fold.to);
        previous = Some(key);
    }
    Ok(())
}

fn valid_interval(
    text: &str,
    starts: &[u64],
    fold: &folds::Closed,
) -> Result<(), Error> {
    let Ok(line) = starts.binary_search(&fold.from) else {
        return Err(Error::Invalid);
    };
    let end = starts
        .binary_search(&fold.to)
        .or_else(|_| {
            (fold.to == text.len() as u64).then_some(starts.len()).ok_or(())
        })
        .map_err(|()| Error::Invalid)?;
    if fold.from >= fold.to
        || fold.lines < 2
        || fold.line != line as u64
        || fold.lines != (end - line) as u64
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub fn surrounding(
    text: &str,
    at: usize,
    before: usize,
    after: usize,
    folds: &[folds::Closed],
) -> (usize, usize) {
    if folds.is_empty() {
        return crate::rows::surrounding(text, at, before, after);
    }
    let mut starts = Vec::new();
    let mut offset = 0;
    let mut closed = folds.iter().peekable();
    let mut hidden = 0;
    for line in text.split_inclusive('\n') {
        if offset >= hidden {
            starts.push(offset);
        }
        while closed
            .peek()
            .is_some_and(|fold| crate::at_of(fold.from) <= offset)
        {
            hidden = hidden.max(crate::at_of(closed.next().unwrap().to));
        }
        offset += line.len();
    }
    if starts.is_empty() {
        return (0, text.len());
    }
    let on = starts.partition_point(|start| *start <= at).saturating_sub(1);
    let from = starts[on.saturating_sub(before)];
    let to = starts
        .get(on.saturating_add(after).saturating_add(1))
        .copied()
        .unwrap_or(text.len());
    (from, to)
}

pub fn column_cell<'a>(
    snapshot: &'a Snapshot,
    row: &crate::rows::Row,
    col: usize,
    width: usize,
) -> (char, Option<&'a folds::Closed>) {
    if col >= width || !row.first || row.placement.is_some() {
        return (' ', None);
    }
    let fold = snapshot.candidates.iter().rfind(|v| {
        v.range.from <= row.at as u64
            && (row.at as u64) < v.range.to
            && (row.folded == 0 || v.range.to >= row.end as u64)
            && crate::at_of(v.level - 1).min(width - 1) == col
    });
    let Some(fold) = fold else { return (' ', None) };
    if fold.range.from == row.at as u64 {
        (if fold.closed { '+' } else { '-' }, Some(&fold.range))
    } else {
        ('│', None)
    }
}

pub fn paint_column(
    frame: &mut crate::Frame,
    rows: &[Option<crate::rows::Row>],
    snapshot: &Snapshot,
    width: usize,
    theme: &reovim_sdk::sgr::Theme,
) {
    if width == 0 {
        return;
    }
    for (on, row) in rows.iter().enumerate() {
        let glyphs: alloc::string::String = (0..width)
            .map(|col| {
                row.as_ref()
                    .map_or(' ', |row| column_cell(snapshot, row, col, width).0)
            })
            .collect();
        crate::view_options::prefix(
            frame,
            on,
            &glyphs,
            reovim_sdk::sgr::FOLD_COLUMN,
            theme,
        );
    }
}

pub fn preparing(ctx: &dyn Calls, window: Rd) -> Result<bool, Error> {
    let context: regions::Context =
        decode(&ops::bytes(ctx, cell::resolve(ctx, window, "context")?)?)?;
    if context.folds == NONE {
        return Ok(false);
    }
    let h = ctx.open(context.folds, Rights::READ)?;
    let mut call = folds::Call(&mut &*ctx, h);
    let result = call.revision().and_then(|revision| {
        let answer = call.candidates(folds::Query {
            over: revision.over,
            head: revision.head,
            generation: revision.generation,
            from: 0,
            to: 0,
        });
        match answer {
            Err(Error::Busy) => Ok(true),
            // A stable current fence is a refusal, not preparation.
            Err(Error::Stale) => call.revision().map(|now| now != revision),
            _ => Ok(false),
        }
    });
    ops::close(ctx, h)?;
    match result {
        Err(Error::Busy | Error::Stale) => Ok(true),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_ranges_require_true_whole_line_metadata_and_nesting() {
        let text = "a\nb\nc\nd\n";
        let outer = folds::Closed { from: 0, to: 8, line: 0, lines: 4 };
        let inner = folds::Closed { from: 2, to: 6, line: 1, lines: 2 };
        assert_eq!(validate(text, &[outer.clone(), inner.clone()]), Ok(()));
        let crossing = folds::Closed { to: 8, lines: 3, ..inner };
        let short = folds::Closed { to: 6, lines: 3, ..outer };
        assert_eq!(validate(text, &[short, crossing]), Err(Error::Invalid));
        assert_eq!(
            validate(text, &[inner.clone(), outer.clone()]),
            Err(Error::Invalid)
        );
        assert_eq!(
            validate(text, &[outer.clone(), outer]),
            Err(Error::Invalid)
        );
        assert_eq!(
            validate(text, &[folds::Closed { from: 1, ..inner }]),
            Err(Error::Invalid)
        );
        assert_eq!(
            validate(
                "a\nb",
                &[folds::Closed { from: 0, to: 3, line: 0, lines: 2 }]
            ),
            Ok(())
        );
    }
}
