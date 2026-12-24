//! Which folds are closed after an edit: the one place that says it for
//! marker, indent and syntax folds.

use super::{Candidate, State, carry::Carried};
use crate::counted;
use alloc::vec::Vec;

/// Lines that nobody saw, as `from..to` in order: they lay in a closed fold
/// or were put since. Any other line stays in sight.
#[derive(Clone, Debug, Default)]
pub struct Unseen(Vec<(usize, usize)>);

/// The lines of `fold`, as `from..to`.
fn lines_of(fold: &Candidate) -> (usize, usize) {
    let from = counted(fold.range.line);
    (from, from + counted(fold.range.lines))
}

impl Unseen {
    fn of(mut lines: Vec<(usize, usize)>) -> Self {
        lines.sort_unstable();
        let mut whole: Vec<(usize, usize)> = Vec::new();
        for (from, to) in lines.into_iter().filter(|(from, to)| from < to) {
            match whole.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => whole.push((from, to)),
            }
        }
        Self(whole)
    }

    fn holds(&self, fold: &Candidate) -> bool {
        let (from, to) = lines_of(fold);
        let past = self.0.partition_point(|lines| lines.0 <= from);
        past.checked_sub(1).is_some_and(|at| self.0[at].1 >= to)
    }
}

/// The folds of a new scan that are closed. One that was there keeps its
/// state: that is a person's word. An edit closes nothing that was open, so
/// a new one over a line that was in sight is open, and so is one put into
/// a fold that stays open. Any other follows the level, as all do where no
/// edit asked for the scan.
pub(super) fn closed(
    candidates: &[Candidate],
    (level, unseen): (u64, Option<Unseen>),
    closed: impl Fn(&Candidate) -> bool,
    known: impl Fn(&Candidate) -> bool,
) -> Vec<Candidate> {
    let mut out = Vec::new();
    // The folds around the one looked at, and whether each stays open.
    let mut around: Vec<(u64, bool)> = Vec::new();
    for new in candidates {
        while around.last().is_some_and(|(to, _)| *to < new.range.to) {
            around.pop();
        }
        let shut = closed(new);
        let seen = || unseen.as_ref().is_some_and(|lines| !lines.holds(new));
        let stays = !shut
            && (seen()
                || around.last().is_some_and(|(_, open)| *open)
                || known(new));
        around.push((new.range.to, stays));
        if shut || !stays && new.depth as u64 > level {
            out.push(new.clone());
        }
    }
    out
}

impl State {
    /// Keep which lines were out of sight before `edits`, for the scan
    /// after them. Folds that were never made hid nothing on purpose.
    pub(super) fn look_away(&mut self, edits: &Carried<'_>) {
        let lines = match self.unseen.take() {
            Some(Unseen(lines)) => lines,
            None if self.pending()
                || !self.prepared
                || self.fault.is_some() =>
            {
                return;
            }
            None => self.closed.iter().map(lines_of).collect(),
        };
        let carried = lines.into_iter().filter_map(|run| edits.run(run));
        let lines = carried.chain(edits.new_lines()).collect();
        self.unseen = Some(Unseen::of(lines));
    }

    pub(super) fn retained(
        &mut self,
        candidates: &[Candidate],
        level: u64,
    ) -> Vec<Candidate> {
        let unseen = self.unseen.take();
        let sorted = |old: &[Candidate]| {
            let mut old = old.to_vec();
            old.sort_by_key(|v| v.range.from);
            old
        };
        let one = |old: &[Candidate], new: &Candidate| {
            let at = old.partition_point(|v| v.range.from < new.range.from);
            let here = old[at..].iter();
            here.take_while(|old| old.range.from == new.range.from)
                .any(|old| identity(old, new, candidates))
        };
        let (shut, known) = (sorted(&self.closed), sorted(&self.candidates));
        closed(
            candidates,
            (level, unseen),
            |new| one(&shut, new),
            |new| one(&known, new),
        )
    }
}

/// Whether `new` is `old`, which begins where it does.
fn identity(
    old: &Candidate,
    new: &Candidate,
    candidates: &[Candidate],
) -> bool {
    if old.range.to == new.range.to {
        return true;
    }
    // Depth can name a different fold after levels shift at one header.
    old.depth == new.depth
        && !candidates.iter().any(|candidate| {
            candidate.range.from == old.range.from
                && candidate.range.to == old.range.to
        })
}
