//! Runs keep their provider and source coordinates until composition.

use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use reovim_client_api::looks;
use reovim_kernel_interface::{Calls, Error, Handle, Rd};

use super::{Key, Tui};

pub(super) type Answers = BTreeMap<Rd, Answer>;

#[derive(Clone)]
pub(super) struct Answer {
    range: looks::Range,
    items: Rc<[looks::Look]>,
    settled: bool,
}

impl Answer {
    fn overlap(&self, range: &looks::Range) -> Vec<looks::Look> {
        let start = self.range.from.max(range.from);
        let end = self.range.to.min(range.to);
        self.items
            .iter()
            .filter_map(|item| {
                let from = item.from.max(start);
                let to = item.to.min(end);
                (from < to).then(|| looks::Look { from, to, ..item.clone() })
            })
            .collect()
    }
}

impl Tui {
    pub(super) fn last_answers(&self, key: &Key) -> (Answers, bool) {
        let Some(laid) = &self.laid else { return Default::default() };
        let held = self.pane.presentation.borrow();
        let Some(previous) = held.as_ref() else { return Default::default() };
        let old = &previous.key;
        // Plain history buffers have no draft generation. For these, only
        // the same read of the same text is safe across a scroll.
        let known = if laid.tracked {
            key.generation.is_some()
        } else {
            laid.history && Rc::ptr_eq(&old.text, &key.text)
        };
        if !known || !laid.utf8 || !old.compatible(key) {
            return Default::default();
        }
        let mut answers = previous.answers.clone();
        answers.retain(|rd, _| key.providers.contains(rd));
        (answers, self.continuing && old.same(key))
    }

    pub(super) fn looks(
        &self,
        bytes: (usize, usize),
        answers: &mut Answers,
        resume: bool,
    ) -> Vec<looks::Look> {
        let Some(laid) = self.laid.as_ref() else { return Vec::new() };
        let range = looks::Range {
            window: self.pane.window,
            from: crate::as64(bytes.0 + self.origin()),
            to: crate::as64(bytes.1 + self.origin()),
        };
        let mut found = Vec::new();
        for &(rd, h) in &laid.looks {
            self.read_runs(rd, h, &range, answers, resume);
            let items = answers
                .get(&rd)
                .map_or_else(Vec::new, |answer| answer.overlap(&range));
            found.extend(crate::local_looks(items, self.origin()));
        }
        found.sort_by_key(|look| look.priority);
        found
    }

    fn read_runs(
        &self,
        rd: Rd,
        h: Handle,
        range: &looks::Range,
        answers: &mut Answers,
        resume: bool,
    ) {
        // A retry in another pane must not displace completed work.
        if resume
            && answers
                .get(&rd)
                .is_some_and(|old| old.settled && old.range == *range)
        {
            return;
        }
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let result = self
            .timed_looks(rd, || looks::Call(&mut ctx, h).runs(range.clone()));
        if let Err(error) = result {
            crate::grumbled(&own, rd, error);
            self.retry_if(error == Error::Busy);
        }
        match result {
            Ok(runs) => {
                self.retry_if(!runs.settled);
                self.settle_changes(rd, range, runs.settled);
                let items =
                    self.pane.layout.present(&own, rd, Some(range), runs);
                let answer = Answer {
                    range: range.clone(),
                    items: items.items.into(),
                    settled: items.settled,
                };
                answers.insert(rd, answer);
            }
            Err(Error::Busy) => {
                answers.entry(rd).and_modify(|old| old.settled = false);
            }
            Err(_) => {
                answers.remove(&rd);
            }
        }
    }
}
