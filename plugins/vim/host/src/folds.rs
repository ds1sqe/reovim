//! Fold reads expose retained window policy, never parsing or execution.

use alloc::{rc::Rc, vec::Vec};
use reovim_client_api::{draft, folds};
use reovim_kernel_interface::{Calls, Error, Kind, Rd};
use reovim_sdk::ops;
use reovim_text_api::history;

use crate::{Editor, Stay};

impl Editor {
    fn fold_stay(&self, rd: Rd) -> Result<Rc<Stay>, Error> {
        self.stays
            .borrow()
            .values()
            .find(|stay| stay.cells.folds == rd)
            .cloned()
            .or_else(|| self.stay().ok().filter(|stay| stay.cells.folds == rd))
            .ok_or(Error::Gone)
    }

    pub(super) fn prepare_fold_frame(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<(), Error> {
        let generation = draft::Call(&mut &*ctx, stay.h).generation()?;
        if stay.fold_content.get() != generation {
            let bytes = ops::whole(ctx, stay.h)?;
            self.tree_changed(ctx, stay.draft)?;
            self.vim.borrow_mut().refresh_window(stay.window, &bytes)?;
            self.remember_fold_content(stay.draft, generation);
        }
        Ok(())
    }

    pub(super) fn remember_fold_content(&self, draft: Rd, generation: u64) {
        for stay in
            self.stays.borrow().values().filter(|stay| stay.draft == draft)
        {
            stay.fold_content.set(generation);
        }
        if let Ok(stay) = self.stay()
            && stay.draft == draft
        {
            stay.fold_content.set(generation);
        }
    }

    pub(super) fn publish_folds(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let stays: Vec<_> = self.stays.borrow().values().cloned().collect();
        for stay in stays {
            self.publish_window_folds(ctx, &stay)?;
        }
        let stay = self.stay()?;
        self.publish_window_folds(ctx, &stay)
    }

    fn publish_window_folds(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<(), Error> {
        let generation =
            self.vim.borrow().window_fold_generation(stay.window)?;
        if stay.fold_published.get() != Some(generation) {
            ctx.changed(stay.cells.folds, Kind::Modify)?;
            stay.fold_published.set(Some(generation));
        }
        Ok(())
    }
}

impl folds::Api for Editor {
    fn candidates(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        query: folds::Query,
    ) -> Result<Vec<folds::Fold>, Error> {
        let revision = folds::Api::revision(self, ctx, rd)?;
        if (query.over, query.head, query.generation)
            != (revision.over, revision.head, revision.generation)
        {
            return Err(Error::Stale);
        }
        let stay = self.fold_stay(rd)?;
        self.vim.borrow().fold_candidates(stay.window, query.from, query.to)
    }

    fn revision(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<folds::Revision, Error> {
        let stay = self.fold_stay(rd)?;
        let content = draft::Call(&mut &*ctx, stay.h).generation()?;
        if content != stay.fold_content.get() {
            return Err(Error::Stale);
        }
        let (generation, _) = self.vim.borrow().window_folds(stay.window)?;
        let head = if stay.modifiable {
            history::Call(&mut &*ctx, stay.h).tree()?.head
        } else {
            content
        };
        Ok(folds::Revision { over: stay.draft, head, generation })
    }

    fn closed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        query: folds::Query,
    ) -> Result<Vec<folds::Closed>, Error> {
        let revision = folds::Api::revision(self, ctx, rd)?;
        if (query.over, query.head, query.generation)
            != (revision.over, revision.head, revision.generation)
        {
            return Err(Error::Stale);
        }
        let stay = self.fold_stay(rd)?;
        self.vim.borrow().closed_folds(stay.window, query.from, query.to)
    }
}
