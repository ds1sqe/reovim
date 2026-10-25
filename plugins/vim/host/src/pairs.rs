//! Optional pairing calls never lend an engine borrow across the ABI.
use crate::{Editor, Key};
use reovim_client_api::pairs::{self, PairDecision, PairKey};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;

impl Editor {
    pub(super) fn pair_key(
        &self,
        ctx: &dyn Calls,
        scalar: char,
    ) -> Result<(), Error> {
        let at = self.vim.borrow().insertion_cursor() as u64;
        let draft = self.vim.borrow().buffer().ok_or(Error::Gone)?;
        let mut key =
            PairKey { draft, at, cursor: at, scalar: u64::from(scalar) };
        self.tree_current(ctx)?;
        let before = self.pair_call(ctx, &key, false)?;
        let active = before.active;
        if active {
            self.pair_reserve(ctx)?;
        }
        if before.handled {
            self.pair_apply(ctx, before)?;
        } else {
            let effect = self.vim.borrow_mut().pair_scalar(scalar);
            self.act(ctx, effect)?;
        }
        if !active {
            return Ok(());
        }
        key.cursor = self.vim.borrow().insertion_cursor() as u64;
        *self.pair_pending.borrow_mut() = Some(key);
        self.pair_resume(ctx)
    }

    fn pair_reserve(&self, mut ctx: &dyn Calls) -> Result<(), Error> {
        reovim_client_api::draft::Call(&mut ctx, self.handle()?).reserve(2)
    }

    pub(super) fn pair_waited(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        if let Some(cut) = self.interrupting() {
            let mut input = self.queue.borrow()[cut].clone();
            self.interrupted_inputs(cut);
            self.pair_clear(ctx);
            input.press.key = reovim_client_api::Key::Esc.code();
            let effect = self.key(input);
            self.performed(ctx, effect)?;
            self.vim.borrow_mut().unfed();
            self.tail();
            return Ok(true);
        }
        let command = self.queue.borrow().front().is_some_and(|queued| {
            !matches!(Key::of(queued.press.key), Some(Key::Char(_)))
        });
        if command {
            self.pair_clear(ctx);
            return Ok(true);
        }
        if self.pair_busy.get() {
            return Ok(false);
        }
        self.pair_resume(ctx)?;
        self.tail();
        Ok(!self.pair_busy.get())
    }

    fn pair_resume(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let key = self.pair_pending.borrow().clone().ok_or(Error::Invalid)?;
        if let Err(error) = self.tree_current(ctx) {
            self.pair_clear(ctx);
            self.queue.borrow_mut().clear();
            self.says("Syntax changed; pair cancelled");
            return self.pair_failed(ctx, error);
        }
        match self.pair_call(ctx, &key, true) {
            Err(Error::Busy) => {
                self.pair_busy.set(true);
                Ok(())
            }
            Ok(reply) => {
                self.pair_pending.borrow_mut().take();
                self.tree_current(ctx)?;
                self.pair_apply(ctx, reply)
            }
            Err(error) => {
                self.pair_clear(ctx);
                self.queue.borrow_mut().clear();
                self.says("Pair query failed; accepted text retained");
                self.pair_failed(ctx, error)
            }
        }
    }

    fn pair_failed(&self, ctx: &dyn Calls, error: Error) -> Result<(), Error> {
        if error == Error::Stale {
            self.reloaded(ctx)?;
        }
        Ok(())
    }

    fn pair_apply(
        &self,
        ctx: &dyn Calls,
        reply: PairDecision,
    ) -> Result<(), Error> {
        if !reply.handled {
            return Ok(());
        }
        let effect = self.vim.borrow_mut().pair_decision(reply)?;
        self.act(ctx, effect)
    }

    fn pair_call(
        &self,
        mut ctx: &dyn Calls,
        key: &PairKey,
        after: bool,
    ) -> Result<PairDecision, Error> {
        let rd = self.pair_service.get().ok_or(Error::Gone)?;
        let h = ctx.open(rd, Rights::READ)?;
        let result = if after {
            pairs::Call(&mut ctx, h).after(key.clone())
        } else {
            pairs::Call(&mut ctx, h).before(key.clone())
        };
        let _ = ops::close(ctx, h);
        result
    }

    pub(super) fn pair_clear(&self, mut ctx: &dyn Calls) {
        self.pair_pending.borrow_mut().take();
        let Some(rd) = self.pair_service.get() else { return };
        let Some(draft) = self.vim.borrow().buffer() else { return };
        if let Ok(h) = ctx.open(rd, Rights::READ) {
            let _ = pairs::Call(&mut ctx, h).clear(draft);
            let _ = ops::close(ctx, h);
        }
    }
}
