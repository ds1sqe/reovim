//! Checkout completion walks remaining drafts without flushing their edits.

use super::{Browse, Phase};
use crate::{Git, blame, preview, schedule};
use alloc::{format, vec::Vec};
use reovim_client_api::draft;
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};

pub(super) struct Refresh {
    drafts: Vec<Rd>,
    at: usize,
}

impl Browse {
    pub(super) fn checkout_step(
        &mut self,
        ctx: &dyn Calls,
        git: &Git,
    ) -> Result<bool, Error> {
        let state = result::Call(&mut &*ctx, self.handle()?).state()?;
        if !state.ready {
            return Ok(true);
        }
        let message = if state.error.is_empty() {
            "Checkout complete".into()
        } else {
            format!(
                "Git checkout: {}\n{}{}",
                state.error,
                preview::display(&state.detail, 16384)?,
                if state.truncated { "\n[diagnostic truncated]" } else { "" },
            )
        };
        git.messages.push(
            ctx,
            if state.error.is_empty() { 6 } else { 4 },
            &message,
        )?;
        let rd = repository::Call(&mut &*ctx, self.repo).status()?;
        let handle = ctx.open(rd, Rights::READ)?;
        self.close_query(ctx);
        self.query = Some(handle);
        self.phase = Phase::Status;
        Ok(true)
    }

    pub(super) fn status_step(
        &mut self,
        ctx: &dyn Calls,
        git: &Git,
    ) -> Result<bool, Error> {
        let h = self.handle()?;
        let state = result::Call(&mut &*ctx, h).state()?;
        if !state.ready {
            return Ok(true);
        }
        if state.error.is_empty() {
            let page = result::Call(&mut &*ctx, h)
                .status(result::Page { first: 0, count: 1 })?;
            git.messages.push(
                ctx,
                6,
                &format!(
                    "HEAD: {} {}",
                    if page.head.reference.is_empty() {
                        "detached".into()
                    } else {
                        preview::display(&page.head.reference, 4096)?
                    },
                    blame::hash(&page.head.commit),
                ),
            )?;
        } else {
            git.messages.push(
                ctx,
                4,
                &format!("Git: could not requery HEAD: {}", state.error),
            )?;
        }
        self.close_query(ctx);
        let list = cell::resolve(ctx, ROOT, "/self/dev/buffers")?;
        let drafts = ops::children(ctx, list)?;
        self.phase = Phase::Refresh(Refresh { drafts, at: 0 });
        Ok(true)
    }

    pub(super) fn refresh_step(
        &mut self,
        ctx: &dyn Calls,
        git: &Git,
    ) -> Result<bool, Error> {
        if !self.refreshed(ctx, git)? {
            return Ok(true);
        }
        let Phase::Refresh(refresh) = &mut self.phase else {
            return Err(Error::Invalid);
        };
        let Some(&rd) = refresh.drafts.get(refresh.at) else {
            return Ok(false);
        };
        refresh.at += 1;
        match start(ctx, rd) {
            Ok(h) => self.query = Some(h),
            Err(Error::Gone | Error::Unsupported) => {}
            Err(error) => {
                git.messages.push(
                    ctx,
                    4,
                    &format!("Git refresh {rd:?}: {error:?}; draft preserved"),
                )?;
            }
        }
        Ok(true)
    }

    fn refreshed(&mut self, ctx: &dyn Calls, git: &Git) -> Result<bool, Error> {
        let Some(h) = self.query else { return Ok(true) };
        let answer = ops::read(ctx, h, 0, 4096)
            .and_then(|bytes| reovim_sdk::decode::<draft::Refresh>(&bytes));
        let state = match answer {
            Ok(state) => state,
            Err(error) => {
                self.close_query(ctx);
                git.messages.push(ctx, 4, &format!(
                    "Git refresh: {error:?}; continuing with remaining drafts",
                ))?;
                return Ok(true);
            }
        };
        if !state.done {
            return Ok(false);
        }
        self.close_query(ctx);
        if !state.error.is_empty() {
            git.messages.push(
                ctx,
                4,
                &format!(
                    "Git refresh: {}{}",
                    state.error,
                    if state.external {
                        "; draft preserved (external change)"
                    } else {
                        "; draft preserved"
                    },
                ),
            )?;
        }
        Ok(true)
    }
}

fn start(
    ctx: &dyn Calls,
    rd: Rd,
) -> Result<reovim_kernel_interface::Handle, Error> {
    let generation = schedule::generation(ctx, rd)?;
    let h = ctx.open(rd, Rights::WRITE)?;
    let outcome = draft::Call(&mut &*ctx, h).refresh(generation);
    let _ = ops::close(ctx, h);
    ctx.open(outcome?, Rights::READ)
}
