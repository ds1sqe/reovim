//! Directory views acquire source capabilities only while held and driven.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::RefCell;
use reovim_kernel_interface::{
    Calls, DriverId, Error, Flags, Kind, Rd, Rights, part,
};
use reovim_pattern::Pattern;
use reovim_search_api::{MATCHES, OUTCOMES, directory, directory_progress};

use crate::walk::Walk;
use crate::{VIEW, encoded};

struct View {
    source: Rd,
    matches: Rd,
    progress: Rd,
    readers: usize,
    epoch: u64,
    work: Option<Walk>,
    entries: Vec<u8>,
    outcomes: Vec<directory::Outcome>,
    record: directory_progress::Progress,
    error: Option<Error>,
    working: bool,
}

#[derive(Default)]
pub struct Containers(RefCell<BTreeMap<Rd, View>>);

impl Containers {
    pub fn contains(&self, rd: Rd) -> bool {
        self.0.borrow().contains_key(&rd)
    }

    pub fn create(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        source: Rd,
        pattern: Pattern,
    ) -> Result<(), Error> {
        ctx.report(rd, VIEW, &[directory::decl()])?;
        let matches = ctx.register(DriverId(0), rd, Some("matches"))?;
        ctx.report(matches, Flags::READ, &[])?;
        let progress = progress(ctx, rd)?;
        ctx.name(progress, Some("progress"))?;
        let work = Walk::new(source, pattern);
        let record = work.progress.clone();
        self.0.borrow_mut().insert(
            rd,
            View {
                source,
                matches,
                progress,
                readers: 0,
                epoch: 0,
                work: Some(work),
                entries: Vec::new(),
                outcomes: Vec::new(),
                record,
                error: None,
                working: false,
            },
        );
        Ok(())
    }

    pub fn open(&self, rd: Rd, rights: Rights) {
        if let Some(view) = self.0.borrow_mut().get_mut(&rd) {
            view.readers += usize::from(rights.contains(Rights::READ));
        }
    }

    pub fn close(&self, ctx: &dyn Calls, rd: Rd) -> Option<Result<(), Error>> {
        let mut views = self.0.borrow_mut();
        let view = views.get_mut(&rd)?;
        view.readers = view.readers.saturating_sub(1);
        if view.readers != 0 {
            return Some(Ok(()));
        }
        let mut view = views.remove(&rd)?;
        drop(views);
        if let Some(work) = &mut view.work {
            work.close(ctx);
        }
        Some(ctx.unregister(rd))
    }

    pub fn seek(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        pattern: Pattern,
    ) -> Result<(), Error> {
        let old = self.0.borrow().get(&rd).ok_or(Error::Gone)?.progress;
        let fresh = progress(ctx, rd)?;
        ctx.name(old, None)?;
        ctx.name(fresh, Some("progress"))?;
        let mut views = self.0.borrow_mut();
        let view = views.get_mut(&rd).ok_or(Error::Gone)?;
        let old = view.progress;
        let mut previous = view.work.take();
        let work = Walk::new(view.source, pattern);
        view.record = work.progress.clone();
        view.work = Some(work);
        view.progress = fresh;
        view.epoch += 1;
        view.entries.clear();
        view.outcomes.clear();
        view.error = None;
        view.working = false;
        let matches = view.matches;
        drop(views);
        if let Some(work) = &mut previous {
            work.close(ctx);
        }
        let _ = ctx.unregister(old);
        ctx.changed(matches, Kind::Modify)
    }

    pub fn outcomes(
        &self,
        rd: Rd,
        first: u64,
    ) -> Result<directory::Outcomes, Error> {
        let views = self.0.borrow();
        let view = views.get(&rd).ok_or(Error::Invalid)?;
        let first = usize::try_from(first).map_err(|_| Error::Invalid)?;
        if first > view.outcomes.len() {
            return Err(Error::Invalid);
        }
        let end = (first + 256).min(view.outcomes.len());
        let next = if end == view.outcomes.len() { 0 } else { end as u64 };
        Ok(directory::Outcomes {
            items: view.outcomes[first..end].to_vec(),
            next,
        })
    }

    pub fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
        budget: usize,
    ) -> Option<Result<Vec<u8>, Error>> {
        let owner = self.0.borrow().iter().find_map(|(owner, view)| {
            (rd == view.matches || rd == view.progress).then_some(*owner)
        })?;
        Some(self.read_view(ctx, owner, rd, at, len, budget))
    }

    fn read_view(
        &self,
        ctx: &dyn Calls,
        owner: Rd,
        rd: Rd,
        at: u64,
        len: usize,
        budget: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut views = self.0.borrow_mut();
        let view = views.get_mut(&owner).ok_or(Error::Gone)?;
        if rd == view.progress {
            return Ok(part(&reovim_sdk::encode(&view.record), at, len));
        }
        if at < view.entries.len() as u64 || len == 0 {
            return Ok(part(&view.entries, at, len));
        }
        if let Some(error) = view.error {
            return Err(error);
        }
        if view.readers == 0 {
            return Err(Error::Busy);
        }
        let Some(mut work) = view.work.take() else {
            return view
                .working
                .then_some(Error::Busy)
                .map_or_else(|| Ok(Vec::new()), Err);
        };
        view.working = true;
        let epoch = view.epoch;
        let room = MATCHES - view.entries.len() / reovim_search_api::ENTRY;
        drop(views);
        let outcome = work.step(ctx, budget, room);
        self.publish(ctx, owner, rd, epoch, work, outcome)?;
        let views = self.0.borrow();
        let view = views.get(&owner).ok_or(Error::Gone)?;
        if at < view.entries.len() as u64 {
            return Ok(part(&view.entries, at, len));
        }
        if let Some(error) = view.error {
            return Err(error);
        }
        if view.work.is_some() { Err(Error::Busy) } else { Ok(Vec::new()) }
    }

    fn publish(
        &self,
        ctx: &dyn Calls,
        owner: Rd,
        matches: Rd,
        epoch: u64,
        mut work: Walk,
        outcome: Result<crate::walk::Step, Error>,
    ) -> Result<(), Error> {
        let mut views = self.0.borrow_mut();
        let current = views.get_mut(&owner).filter(|view| view.epoch == epoch);
        let Some(view) = current else {
            drop(views);
            work.close(ctx);
            return Err(Error::Busy);
        };
        view.working = false;
        let before = view.record.clone();
        let old_rows = view.entries.len();
        match outcome {
            Ok(step) => append(view, step),
            Err(error) => view.error = Some(error),
        }
        view.record = work.progress.clone();
        view.record.matched =
            (view.entries.len() / reovim_search_api::ENTRY) as u64;
        let progress = view.progress;
        let changed = view.record != before;
        let arrived = view.entries.len() != old_rows;
        let ended = work.whole() || view.error.is_some();
        if ended {
            drop(views);
            work.close(ctx);
        } else {
            view.work = Some(work);
            drop(views);
        }
        if changed {
            ctx.changed(progress, Kind::Modify)?;
        }
        if arrived || ended {
            ctx.changed(matches, Kind::Modify)?;
        }
        Ok(())
    }
}

fn append(view: &mut View, step: crate::walk::Step) {
    view.error = step.error;
    let room = MATCHES - view.entries.len() / reovim_search_api::ENTRY;
    if step.found.len() > room {
        view.error = Some(Error::NoSpace);
    }
    view.entries.extend(encoded(&step.found[..step.found.len().min(room)]));
    if let Some(outcome) = step.outcome {
        if view.outcomes.len() == OUTCOMES {
            view.error = Some(Error::NoSpace);
        } else {
            view.outcomes.push(outcome);
        }
    }
}

fn progress(ctx: &dyn Calls, view: Rd) -> Result<Rd, Error> {
    let rd = ctx.register(DriverId(0), view, None)?;
    if let Err(error) =
        ctx.report(rd, Flags::READ, &[directory_progress::decl()])
    {
        let _ = ctx.unregister(rd);
        return Err(error);
    }
    Ok(rd)
}
