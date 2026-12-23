//! Syntax facts become bounded whole-line candidates in normal owner turns.

use super::{Candidate, Closed, State, progress};
use alloc::vec::Vec;
use core::ops::Range;
use reovim_kernel_interface::Error;

const MAX_LINES: usize = 262_144;

#[derive(Clone, Debug, Default)]
pub(super) struct Source {
    pub waiting: bool,
    pub work: Option<Work>,
    unsupported: bool,
    crossing: bool,
}

impl Source {
    pub const fn pending(&self) -> bool {
        self.waiting || self.work.is_some()
    }
}

#[derive(Clone, Debug)]
enum Phase {
    Lines,
    Ranges,
    Nest,
    Done,
}

#[derive(Clone, Debug)]
pub(super) struct Work {
    ranges: Vec<Range<u64>>,
    starts: Vec<usize>,
    found: Vec<Candidate>,
    stack: Vec<usize>,
    phase: Phase,
    at: usize,
    dropped: usize,
}

impl Work {
    fn new(ranges: &[Range<u64>]) -> Result<Self, Error> {
        if ranges.len() > super::MAX_FOLDS {
            return Err(Error::NoSpace);
        }
        Ok(Self {
            ranges: ranges.into(),
            starts: alloc::vec![0],
            found: Vec::new(),
            stack: Vec::new(),
            phase: Phase::Lines,
            at: 0,
            dropped: 0,
        })
    }
}

fn step(
    work: &mut Work,
    text: &str,
    spent: &mut progress::FoldStep,
) -> Result<usize, (Error, usize)> {
    match work.phase {
        Phase::Lines => lines(work, text),
        Phase::Ranges => {
            ranges(work, text, spent).map_err(|e| (e, 0))?;
            Ok(0)
        }
        Phase::Nest => {
            nest(work);
            Ok(0)
        }
        Phase::Done => Ok(0),
    }
}

fn lines(work: &mut Work, text: &str) -> Result<usize, (Error, usize)> {
    let end = (work.at + 16).min(text.len());
    let bytes = end - work.at;
    for at in work.at..end {
        if text.as_bytes()[at] == b'\n' && at + 1 < text.len() {
            work.starts.push(at + 1);
        }
    }
    if work.starts.len() > MAX_LINES {
        return Err((Error::NoSpace, bytes));
    }
    work.at = end;
    if end == text.len() {
        work.phase = Phase::Ranges;
        work.at = 0;
    }
    Ok(bytes)
}

fn ranges(
    work: &mut Work,
    text: &str,
    spent: &mut progress::FoldStep,
) -> Result<(), Error> {
    let Some(range) = work.ranges.get(work.at) else {
        work.found
            .sort_by_key(|v| (v.range.from, core::cmp::Reverse(v.range.to)));
        work.found.dedup_by_key(|v| (v.range.from, v.range.to));
        work.phase = Phase::Nest;
        work.at = 0;
        return Ok(());
    };
    work.at += 1;
    let from = usize::try_from(range.start).map_err(|_| Error::Invalid)?;
    let to = usize::try_from(range.end).map_err(|_| Error::Invalid)?;
    if from >= to || !text.is_char_boundary(from) || !text.is_char_boundary(to)
    {
        return Err(Error::Invalid);
    }
    spent.queries += 2;
    let first = work.starts.partition_point(|&at| {
        spent.units += 1;
        at <= from
    }) - 1;
    let last = work.starts.partition_point(|&at| {
        spent.units += 1;
        at < to
    }) - 1;
    if last == first {
        return Ok(());
    }
    work.found.push(Candidate {
        marker: from,
        depth: 0,
        range: Closed {
            from: work.starts[first] as u64,
            to: work.starts.get(last + 1).copied().unwrap_or(text.len()) as u64,
            line: first as u64,
            lines: (last - first + 1) as u64,
        },
    });
    Ok(())
}

fn nest(work: &mut Work) {
    let Some(value) = work.found.get(work.at) else {
        work.found.retain(|v| v.depth > 0);
        work.phase = Phase::Done;
        return;
    };
    if work
        .stack
        .last()
        .is_some_and(|&i| work.found[i].range.to <= value.range.from)
    {
        work.stack.pop();
        return;
    }
    if work
        .stack
        .last()
        .is_some_and(|&i| work.found[i].range.to < value.range.to)
    {
        work.dropped += 1;
    } else {
        work.found[work.at].depth = work.stack.len() + 1;
        work.stack.push(work.at);
    }
    work.at += 1;
}

fn advance(work: &mut Work, text: &str) -> (progress::FoldStep, Option<Error>) {
    let mut spent = progress::FoldStep::default();
    while spent.units < 4096 && !matches!(work.phase, Phase::Done) {
        if matches!(work.phase, Phase::Ranges)
            && (spent.units + 40 > 4096 || spent.queries + 2 > 128)
        {
            break;
        }
        spent.units += 1;
        let bytes = match step(work, text, &mut spent) {
            Ok(bytes) => bytes,
            Err((error, bytes)) => {
                spent.bytes += bytes;
                return (spent, Some(error));
            }
        };
        spent.bytes += bytes;
    }
    (spent, None)
}

impl State {
    pub(super) fn start_syntax(&mut self, text: &str) {
        self.work = None;
        self.index = None;
        self.resume = progress::Resume::None;
        self.fault = None;
        let source = self.syntax.get_or_insert_with(Source::default);
        source.work = None;
        source.waiting = text.len() <= super::MAX_BYTES;
        if !source.waiting {
            self.fault = Some(Error::NoSpace);
        }
    }

    pub(super) fn supplied(
        &mut self,
        answer: Result<&[Range<u64>], Error>,
    ) -> Option<&'static str> {
        if matches!(answer, Err(Error::Busy)) {
            return None;
        }
        let source = self.syntax.as_mut().expect("syntax request");
        source.waiting = false;
        if matches!(answer, Err(Error::Unsupported)) {
            let report = !source.unsupported;
            source.unsupported = true;
            self.closed.clear();
            self.candidates.clear();
            self.bump();
            return report.then_some("No syntax folds query for this language");
        }
        match answer.and_then(Work::new) {
            Ok(work) => source.work = Some(work),
            Err(error) => {
                self.fault = Some(error);
                self.reported = true;
                self.bump();
                return Some(refusal(error));
            }
        }
        None
    }

    pub(super) fn advance_syntax(
        &mut self,
        text: &str,
        level: u64,
    ) -> (progress::FoldStep, Option<usize>) {
        if matches!(self.resume, progress::Resume::Deferred) {
            self.resume = progress::Resume::Next;
            return (
                progress::FoldStep {
                    pending: true,
                    ..progress::FoldStep::default()
                },
                None,
            );
        }
        self.resume = progress::Resume::None;
        let Some(work) = self.syntax.as_mut().and_then(|s| s.work.as_mut())
        else {
            return (
                progress::FoldStep {
                    pending: self.pending(),
                    ..progress::FoldStep::default()
                },
                None,
            );
        };
        let (mut spent, error) = advance(work, text);
        self.fault = error;
        spent.pending =
            self.fault.is_none() && !matches!(work.phase, Phase::Done);
        if spent.pending {
            return (spent, None);
        }
        let source = self.syntax.as_mut().expect("syntax source");
        let work = source.work.take().expect("syntax work");
        let dropped =
            (work.dropped > 0 && !source.crossing).then_some(work.dropped);
        source.crossing |= work.dropped > 0;
        if self.fault.is_none() {
            self.closed = progress::retained(self, &work.found, level);
            self.candidates = work.found;
        }
        self.bump();
        (spent, dropped)
    }
}

pub(super) const fn refusal(error: Error) -> &'static str {
    match error {
        Error::Stale => "E: syntax folds changed; stale answer refused",
        Error::NoSpace => "E: syntax fold limit exceeded",
        Error::Invalid => "E: invalid syntax fold answer",
        _ => "E: syntax folds failed",
    }
}
