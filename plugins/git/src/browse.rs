//! One repository journey owns its observer beyond the originating draft.

mod catalog;
mod refresh;
mod show;

use crate::Git;
use alloc::{format, vec::Vec};
use reovim_client_api::chrome::{pick_owner, picker};
use reovim_git_api::{repository, result};
use reovim_kernel_interface::{
    Calls, DriverId, Error, Flags, Handle, Rd, Rights,
};
use reovim_sdk::{cell, ops, walk::ROOT};

pub struct Display {
    rd: Rd,
    bytes: Vec<u8>,
    readers: usize,
}

enum Target {
    Branch(Vec<u8>),
    Commit(result::Oid),
}

enum Phase {
    Menu { first: u64, targets: Vec<Target>, done: bool },
    Checkout,
    Status,
    Refresh(refresh::Refresh),
    Show { commit: result::Oid, bytes: Vec<u8> },
}

#[derive(Clone, Copy)]
enum Choice {
    Select(u64),
    Cancel,
}

pub struct Browse {
    owner: Rd,
    epoch: u64,
    repo: Handle,
    query: Option<Handle>,
    branches: bool,
    choice: Option<Choice>,
    phase: Phase,
}

impl Git {
    pub(super) fn start_browse(
        &self,
        ctx: &dyn Calls,
        at: usize,
        branches: bool,
    ) -> Result<(), Error> {
        if self.browse.borrow().is_some() {
            return Err(Error::Busy);
        }
        let repo = self.served.borrow()[at].repo.0;
        let repo = ctx.open(repo, Rights::READ.union(Rights::WRITE))?;
        let outcome = self.begin_browse(ctx, repo, branches);
        if outcome.is_err() {
            let _ = ops::close(ctx, repo);
        }
        outcome
    }

    fn begin_browse(
        &self,
        ctx: &dyn Calls,
        repo: Handle,
        branches: bool,
    ) -> Result<(), Error> {
        let home = *self.home.get().ok_or(Error::Gone)?;
        let owner = ctx.register(DriverId(0), home, None)?;
        let outcome = self.browse_at(ctx, repo, branches, owner);
        if outcome.is_err() {
            let _ = ctx.unregister(owner);
        }
        outcome
    }

    fn browse_at(
        &self,
        ctx: &dyn Calls,
        repo: Handle,
        branches: bool,
        owner: Rd,
    ) -> Result<(), Error> {
        ctx.report(
            owner,
            Flags::READ.union(Flags::WRITE),
            &[pick_owner::decl()],
        )?;
        let rd = if branches {
            repository::Call(&mut &*ctx, repo).branches()?
        } else {
            repository::Call(&mut &*ctx, repo).log(repository::Log {
                reference: Vec::new(),
                path: Vec::new(),
                limit: 4096,
            })?
        };
        let query = ctx.open(rd, Rights::READ)?;
        let prompt = if branches { "Git branches" } else { "Git log" };
        let started = picker_call(ctx, |call| {
            call.start(picker::Start {
                owner,
                prompt: prompt.into(),
                live: false,
            })
        });
        let epoch = started.inspect_err(|_| {
            let _ = ops::close(ctx, query);
        })?;
        *self.browse.borrow_mut() = Some(Browse {
            owner,
            epoch,
            repo,
            query: Some(query),
            branches,
            choice: None,
            phase: Phase::Menu { first: 0, targets: Vec::new(), done: false },
        });
        Ok(())
    }

    pub(super) fn browse_step(&self, ctx: &dyn Calls) {
        let Some(mut browse) = self.browse.borrow_mut().take() else { return };
        let operation =
            if browse.branches { "Git branches" } else { "Git log" };
        match browse.step(ctx, self) {
            Ok(true) => {
                *self.browse.borrow_mut() = Some(browse);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                let message = format!("{operation}: {error:?}");
                let _ = self.messages.push(ctx, 4, &message);
            }
        }
        browse.close(ctx);
    }
}

impl Browse {
    fn step(&mut self, ctx: &dyn Calls, git: &Git) -> Result<bool, Error> {
        match &self.phase {
            Phase::Menu { .. } => self.menu_step(ctx),
            Phase::Checkout => self.checkout_step(ctx, git),
            Phase::Status => self.status_step(ctx, git),
            Phase::Refresh(_) => self.refresh_step(ctx, git),
            Phase::Show { .. } => self.show_step(ctx, git),
        }
    }

    fn handle(&self) -> Result<Handle, Error> {
        self.query.ok_or(Error::Invalid)
    }

    fn close_query(&mut self, ctx: &dyn Calls) {
        if let Some(handle) = self.query.take() {
            let _ = ops::close(ctx, handle);
        }
    }

    fn close(&mut self, ctx: &dyn Calls) {
        self.close_query(ctx);
        let _ = picker_call(ctx, |call| {
            call.cancel(picker::Cancel { owner: self.owner, epoch: self.epoch })
        });
        let _ = ctx.unregister(self.owner);
        let _ = ops::close(ctx, self.repo);
    }
}

impl pick_owner::Api for Git {
    fn choose(
        &self,
        _: &dyn Calls,
        rd: Rd,
        choice: pick_owner::Choice,
    ) -> Result<(), Error> {
        self.choice(rd, choice.epoch, Choice::Select(choice.id))
    }

    fn cancel(&self, _: &dyn Calls, rd: Rd, epoch: u64) -> Result<(), Error> {
        self.choice(rd, epoch, Choice::Cancel)
    }
    fn query(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: pick_owner::Query,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn preview(
        &self,
        _: &dyn Calls,
        _: Rd,
        _: pick_owner::Choice,
    ) -> Result<(), Error> {
        Ok(())
    }
}

impl Git {
    fn choice(&self, rd: Rd, epoch: u64, id: Choice) -> Result<(), Error> {
        let mut browse = self.browse.borrow_mut();
        let browse = browse.as_mut().ok_or(Error::Gone)?;
        if browse.epoch != epoch {
            return Ok(());
        }
        if browse.owner != rd || !matches!(browse.phase, Phase::Menu { .. }) {
            return Err(Error::Gone);
        }
        if browse.choice.is_some() {
            return Err(Error::Busy);
        }
        browse.choice = Some(id);
        Ok(())
    }
}

fn picker_call<T>(
    ctx: &dyn Calls,
    action: impl FnOnce(&mut picker::Call<'_, &dyn Calls>) -> Result<T, Error>,
) -> Result<T, Error> {
    let rd = cell::resolve(ctx, ROOT, "/self/picker/open")?;
    let handle = ctx.open(rd, Rights::WRITE)?;
    let answer = action(&mut picker::Call(&mut &*ctx, handle));
    let _ = ops::close(ctx, handle);
    answer
}

fn ready(ctx: &dyn Calls, handle: Handle) -> Result<bool, Error> {
    let state = result::Call(&mut &*ctx, handle).state()?;
    if state.ready && !state.error.is_empty() {
        return Err(match state.error.as_str() {
            "Stale" => Error::Stale,
            "NoSpace" => Error::NoSpace,
            "Gone" => Error::Gone,
            _ => Error::Unsupported,
        });
    }
    Ok(state.ready)
}
