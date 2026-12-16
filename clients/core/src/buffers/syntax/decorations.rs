//! The view has one resumable decorations query. A second range must
//! leave its cursor intact, even when the second window is drawn first.

use super::{Calls, Error, Syntax, VIEWPORTS, Vec, geometry, view};

type Answer = Result<view::Decorations, Error>;

#[derive(Default)]
pub(super) struct Cache {
    ready: Vec<(view::Range, view::Decorations)>,
    failures: Vec<(view::Range, Error)>,
    pending: Option<view::Range>,
}

impl Cache {
    fn keep(&mut self, range: view::Range, answer: &view::Decorations) {
        if self.ready.len() == VIEWPORTS {
            self.ready.remove(0);
        }
        self.ready.push((range, answer.clone()));
    }

    // The caller may close before collecting its reply. Under pressure
    // the displaced error goes to the log without blocking another range.
    fn defer(&mut self, range: view::Range, error: Error) -> Option<Error> {
        let lost = (self.failures.len() == VIEWPORTS)
            .then(|| self.failures.remove(0).1);
        self.failures.push((range, error));
        lost
    }

    fn take(&mut self, range: &view::Range, generation: u64) -> Option<Answer> {
        if let Some(i) = self.failures.iter().position(|(r, _)| r == range) {
            return Some(Err(self.failures.remove(i).1));
        }
        let (_, answer) = self
            .ready
            .iter()
            .find(|(r, value)| r == range && value.generation == generation)?;
        Some(Ok(answer.clone()))
    }
}

impl Syntax {
    pub(in crate::buffers) fn decorations(
        &mut self,
        mut ctx: &dyn Calls,
        range: &view::Range,
        length: u64,
    ) -> Result<view::Decorations, Error> {
        if range.from > range.to || range.to > length {
            return Err(Error::Invalid);
        }
        let cache = &mut self.decorations;
        // An intersecting language can have no query on a subrange.
        if let Some(answer) = cache.take(range, self.generation) {
            return answer;
        }
        // One slice per miss. A caller can finish an abandoned range but
        // must never see another range's provisional captures or error.
        let active = cache.pending.take().unwrap_or_else(|| range.clone());
        let result = self.exact(&mut ctx, |ctx, h| {
            let answer = view::Call(ctx, h).decorations(active.clone())?;
            Ok((answer.generation, answer))
        });
        let result = result.and_then(|answer| {
            geometry::spans(
                answer.items.iter().map(|item| (item.at, item.len)),
                &active,
                length,
            )?;
            Ok(answer)
        });
        let cache = &mut self.decorations;
        let requested = active == *range;
        let lost = match &result {
            Ok(answer) if answer.settled => {
                cache.keep(active, answer);
                None
            }
            Ok(_) | Err(Error::Busy) => {
                cache.pending = Some(active);
                None
            }
            Err(Error::Gone | Error::Stale) => return result,
            Err(error) if !requested => cache.defer(active, *error),
            Err(_) => None,
        };
        if let Some(error) = lost {
            self.grumbled(ctx, error);
        }
        if requested { result } else { Err(Error::Busy) }
    }
}
