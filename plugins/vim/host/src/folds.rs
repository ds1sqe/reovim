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
        if self.vim.borrow().window_page_wanted(stay.window)?.is_some() {
            self.remember_fold_content(stay.draft, generation);
            return Ok(());
        }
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
        let generation =
            self.vim.borrow().window_fold_generation(stay.window)?;
        let head = if stay.modifiable {
            history::Call(&mut &*ctx, stay.h).current()?.head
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

impl Editor {
    pub(super) fn advance_fold_frame(
        &self,
        ctx: &dyn Calls,
        stay: &Stay,
    ) -> Result<(), Error> {
        let window = stay.window;
        if self.stay()?.asked.get() && self.vim.borrow().buffer().is_none() {
            return Ok(());
        }
        let pending = self.vim.borrow().folds_pending(window)?;
        if pending {
            self.supply_fold_frame(ctx, stay)?;
            self.vim.borrow_mut().advance_folds(window)?;
        }
        let mut vim = self.vim.borrow_mut();
        // The next line of a `:g` would take it off the row again.
        if vim.working() { Ok(()) } else { vim.say_folds_left_out(window) }
    }

    pub(super) fn fold_input_waits(
        &self,
        ctx: &dyn Calls,
    ) -> Result<bool, Error> {
        let stay = self.stay()?;
        let vim = self.vim.borrow();
        if !vim.folds_pending(stay.window)?
            || matches!(
                vim.mode(),
                crate::Mode::Command
                    | crate::Mode::Insert
                    | crate::Mode::Replace
            )
        {
            return Ok(false);
        }
        let open = vim.folds_proven_open(stay.window)?;
        let prefix = vim.showcmd().ends_with('z');
        drop(vim);
        if let Some(cut) = self.fold_interrupting() {
            self.interrupted_inputs(ctx, cut)?;
            self.vim.borrow_mut().interrupted();
            self.vim.borrow_mut().cancel_folds(stay.window)?;
            return Ok(true);
        }
        let key = self
            .queue
            .borrow()
            .front()
            .and_then(|p| reovim_client_api::Key::of(p.press.key));
        if self.pending_fold_control(prefix) {
            return Ok(false);
        }
        if key == Some(reovim_client_api::Key::Char(':')) {
            return Ok(false);
        }
        Ok(!open || prefix || key == Some(reovim_client_api::Key::Char('z')))
    }

    fn pending_fold_control(&self, prefix: bool) -> bool {
        use reovim_client_api::Key;
        let queue = self.queue.borrow();
        let key = |at| queue.get(at).and_then(|p| Key::of(p.press.key));
        let control = |key| matches!(key, Some(Key::Char('R' | 'M')));
        prefix && control(key(0))
            || key(0) == Some(Key::Char('z')) && control(key(1))
    }

    fn fold_interrupting(&self) -> Option<usize> {
        self.queue.borrow().iter().position(|input| {
            input.origin == reovim_client_api::origin::TYPED
                && matches!(
                    reovim_client_api::Key::of(input.press.key),
                    Some(
                        reovim_client_api::Key::Esc
                            | reovim_client_api::Key::Ctrl('c')
                    )
                )
        })
    }
}

pub fn pending_word(
    vim: &reovim_plugin_vim::Vim,
    window: Rd,
) -> Option<Vec<u8>> {
    let mut pending = vim.state().showcmd;
    if vim.folds_pending(window).ok()? {
        pending.push_str(" folds");
    }
    Some(pending.trim_start().as_bytes().to_vec())
}
