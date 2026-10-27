//! Optional pairing accepts input before doing generation-fenced exact work.
use alloc::format;

use crate::Editor;
use reovim_client_api::{
    draft,
    pairs::{self, PairDecision, PairKey},
};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;

#[derive(Clone, Copy)]
pub enum Write {
    Scalar(u64),
    Suffix(u64),
}

impl Editor {
    pub(super) fn pair_send(
        &self,
        mut ctx: &dyn Calls,
        edit: reovim_text_api::text::Edit,
        write: Write,
    ) -> Result<(), Error> {
        let generation = match write {
            Write::Scalar(generation) | Write::Suffix(generation) => generation,
        };
        let result = draft::Call(&mut ctx, self.handle()?).replace_pending(
            draft::PendingEdit {
                expected_generation: generation,
                at: edit.at,
                len: edit.len,
                text: edit.text.clone(),
            },
        );
        if result == Err(Error::NoSpace)
            && matches!(write, Write::Scalar(_))
            && draft::Call(&mut ctx, self.handle()?).generation()? == generation
        {
            return reovim_text_api::text::Call(&mut ctx, self.handle()?)
                .replace(edit);
        }
        result
    }

    pub(super) fn pair_key(
        &self,
        mut ctx: &dyn Calls,
        scalar: char,
    ) -> Result<(), Error> {
        let current = self.tree_current(ctx);
        if !matches!(current, Ok(()) | Err(Error::Stale)) {
            current?;
        }
        let at = self.vim.borrow().insertion_cursor() as u64;
        let draft = self.vim.borrow().buffer().ok_or(Error::Gone)?;
        let mut key = PairKey {
            draft,
            generation: self.pair_generation(ctx)?,
            at,
            cursor: at,
            scalar: u64::from(scalar),
        };
        let Some(before) = self.pair_started(ctx, &key)? else {
            let effect = self.vim.borrow_mut().pair_scalar(scalar);
            return self.act(ctx, effect);
        };
        let active = before.active;
        let pending = self.pair_pending.get().is_some();
        if active && !pending {
            draft::Call(&mut ctx, self.handle()?).reserve(2)?;
        }
        if active && before.handled {
            self.pair_apply(ctx, before)?;
        } else {
            let effect = self.vim.borrow_mut().pair_scalar(scalar);
            self.pair_edit.set(active.then_some(Write::Scalar(key.generation)));
            let result = self.act(ctx, effect);
            self.pair_edit.set(None);
            result?;
        }
        if !active {
            self.pair_pending.take();
            return Ok(());
        }
        key.cursor = self.vim.borrow().insertion_cursor() as u64;
        key.generation = self.pair_generation(ctx)?;
        let accepted = self.pair_accepted(ctx, key);
        match accepted {
            Ok(true) => self.pair_pending.set(Some(draft)),
            Ok(false) => self.pair_pending.set(None),
            Err(error) => return self.pair_failed(ctx, error),
        }
        if !pending {
            self.poll_pairs(ctx)?;
        }
        Ok(())
    }

    /// Advance one exact pair decision when composition has no input ready.
    /// Queued input prevents work; a ready decision never rewinds accepted
    /// text or crosses a generation or insert-session boundary. Returns
    /// whether pending or completed work merits another idle frame soon.
    ///
    /// ```ignore
    /// editor.poll_pairs(&host.own())?;
    /// ```
    ///
    /// # Errors
    /// Failure to read or refresh the editor's current draft.
    pub fn poll_pairs(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let Some(draft) = self.pair_pending.get() else { return Ok(false) };
        if !self.queue.borrow().is_empty() {
            return Ok(true);
        }
        if self.vim.borrow().buffer() != Some(draft)
            || self.vim.borrow().mode() != crate::Mode::Insert
        {
            self.pair_clear(ctx);
            return Ok(false);
        }
        if let Err(error) = self.tree_current(ctx) {
            self.pair_failed(ctx, error)?;
            return Ok(true);
        }
        self.pair_polled(ctx, draft)?;
        Ok(true)
    }

    fn pair_polled(
        &self,
        ctx: &dyn Calls,
        draft: reovim_kernel_interface::Rd,
    ) -> Result<(), Error> {
        match self.pair_poll(ctx, draft) {
            Err(Error::Busy) => Ok(()),
            Err(error) => self.pair_failed(ctx, error),
            Ok(reply) => self.pair_ready(ctx, reply),
        }
    }

    fn pair_poll(
        &self,
        mut ctx: &dyn Calls,
        draft: reovim_kernel_interface::Rd,
    ) -> Result<PairDecision, Error> {
        let rd = self.pair_service.get().ok_or(Error::Gone)?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = pairs::Call(&mut ctx, h).poll(draft);
        let _ = ops::close(ctx, h);
        result
    }

    fn pair_started(
        &self,
        ctx: &dyn Calls,
        key: &PairKey,
    ) -> Result<Option<PairDecision>, Error> {
        match self.pair_before(ctx, key) {
            Ok(reply) => Ok(Some(reply)),
            Err(error) => self.pair_failed(ctx, error).map(|()| None),
        }
    }

    fn pair_ready(
        &self,
        ctx: &dyn Calls,
        reply: PairDecision,
    ) -> Result<(), Error> {
        if !reply.active {
            self.pair_clear(ctx);
            return Ok(());
        }
        if reply.generation != self.pair_generation(ctx)?
            || reply.handled
                && reply.cursor != self.vim.borrow().insertion_cursor() as u64
        {
            return self.pair_failed(ctx, Error::Stale);
        }
        if let Err(error) = self.tree_current(ctx) {
            return self.pair_failed(ctx, error);
        }
        self.pair_pending.take();
        self.pair_apply(ctx, reply)
            .or_else(|error| self.pair_failed(ctx, error))
    }

    fn pair_failed(&self, ctx: &dyn Calls, error: Error) -> Result<(), Error> {
        self.reloaded(ctx)?;
        self.says(&format!(
            "Pair decision cancelled ({error:?}); accepted text retained",
        ));
        Ok(())
    }

    fn pair_generation(&self, mut ctx: &dyn Calls) -> Result<u64, Error> {
        draft::Call(&mut ctx, self.handle()?).generation()
    }

    fn pair_apply(
        &self,
        ctx: &dyn Calls,
        reply: PairDecision,
    ) -> Result<(), Error> {
        if !reply.handled {
            return Ok(());
        }
        if reply.generation != self.pair_generation(ctx)? {
            return Err(Error::Stale);
        }
        let generation = reply.generation;
        let effect = self.vim.borrow_mut().pair_decision(reply)?;
        self.pair_edit.set(Some(Write::Suffix(generation)));
        let result = self.act(ctx, effect);
        self.pair_edit.set(None);
        result
    }

    fn pair_before(
        &self,
        mut ctx: &dyn Calls,
        key: &PairKey,
    ) -> Result<PairDecision, Error> {
        let rd = self.pair_service.get().ok_or(Error::Gone)?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = pairs::Call(&mut ctx, h).before(key.clone());
        let _ = ops::close(ctx, h);
        result
    }

    fn pair_accepted(
        &self,
        mut ctx: &dyn Calls,
        key: PairKey,
    ) -> Result<bool, Error> {
        let rd = self.pair_service.get().ok_or(Error::Gone)?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = pairs::Call(&mut ctx, h).accepted(key);
        let _ = ops::close(ctx, h);
        result
    }

    pub(super) fn pair_clear(&self, mut ctx: &dyn Calls) {
        let pending = self.pair_pending.take();
        let Some(rd) = self.pair_service.get() else { return };
        let Some(draft) = pending.or_else(|| self.vim.borrow().buffer()) else {
            return;
        };
        if let Ok(h) = ctx.open(rd, Rights::READ) {
            let _ = pairs::Call(&mut ctx, h).clear(draft);
            let _ = ops::close(ctx, h);
        }
    }
}
