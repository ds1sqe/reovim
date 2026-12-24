//! Client save jobs reconcile the captured server revision into the draft.

use super::{
    Box, Buffers, Calls, Error, Flags, Handle, Kind, ME, Node, Rd, Rights,
    String, Vec, encode, ops, part, publish,
};
use reovim_sdk::decode;
use reovim_text_api::write_guard;

mod owned;

const MAX_SAVES: usize = 64;

/// The server's job, and a handle on it where the caller waited for one.
type Job = (Rd, Option<Handle>);

/// Which changes on the disk stop a save.
#[derive(Clone, Copy)]
enum Check {
    No,
    /// Any, and a read-only file does too.
    Source,
    /// Any but the one at this version, which somebody was told of.
    Told(u64),
}

pub struct Save {
    draft: Rd,
    target: Option<Rd>,
    held: Option<(Rd, Handle)>,
    status: publish::Status,
    turn: Option<Box<owned::Turn>>,
    closed: bool,
}

impl Save {
    /// The server's job, once the server has the text.
    fn remote(&self) -> Option<Rd> {
        let owned = || self.turn.as_ref()?.remote();
        self.held.map(|(remote, _)| remote).or_else(owned)
    }
}

impl Buffers {
    pub(super) fn saving_idle(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .state
            .borrow()
            .nodes
            .iter()
            .filter_map(|(rd, node)| match node {
                Node::Save(save)
                    if save.draft == draft
                        && !save.status.done
                        && !save.closed =>
                {
                    Some(*rd)
                }
                _ => None,
            })
            .collect();
        for job in jobs {
            self.saved(ctx, job, 0, 0)?;
        }
        let running =
            self.state.borrow().nodes.values().any(|node| match node {
                Node::Save(save) => {
                    save.draft == draft && !save.status.done && !save.closed
                }
                _ => false,
            });
        if running {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn start_saving(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        target: Option<Rd>,
        check: Check,
    ) -> Result<Rd, Error> {
        if self.disposable(ctx, rd) {
            return Err(Error::Unsupported);
        }
        let idle = self.saving_idle(ctx, rd);
        if !matches!(idle, Ok(()) | Err(Error::Busy)) {
            return idle.map(|()| Rd::NONE);
        }
        let waits =
            idle.is_err() || self.on(rd, |draft| draft.command.is_some())?;
        let revision = self.on(rd, |draft| draft.revision())??;
        if expected != 0 && expected != revision {
            return Err(Error::Stale);
        }
        let count = self
            .state
            .borrow()
            .nodes
            .values()
            .filter(|node| matches!(node, Node::Save(_)))
            .count();
        if count >= MAX_SAVES {
            return Err(Error::NoSpace);
        }
        self.writable(rd)?;
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let framed = host.in_frame();
        if waits && !framed && !host.speaks() {
            return Err(Error::Busy);
        }
        if waits || framed {
            return self.start_owned_save(ctx, rd, target, check);
        }
        self.all_flushed(ctx, rd)?;
        // The number the Server gave, where an edit was pending.
        let revision = self.on(rd, |draft| draft.revision())??;
        let job = self.save_job(ctx)?;
        let started = self.begin_save(ctx, job, rd, revision, target, check);
        let held = match started {
            Ok(Some((remote, None))) => {
                // The turns of the poll open the job. A handle given up
                // here in a silence would end it at the server.
                self.follow_save(job, (rd, target), revision, remote);
                return Ok(job);
            }
            Ok(Some((remote, Some(held)))) => (remote, held),
            Ok(None) => {
                ctx.unregister(job)?;
                return Ok(Rd::NONE);
            }
            // The server has captured nothing yet. A turn of the poll
            // asks it again, and this call waits for nothing.
            Err(Error::Busy) if host.speaks() => {
                let _ = ctx.unregister(job);
                return self.start_owned_save(ctx, rd, target, check);
            }
            Err(error) => {
                let _ = ctx.unregister(job);
                return Err(error);
            }
        };
        let status = owned::running(revision);
        self.state.borrow_mut().nodes.insert(
            job,
            Node::Save(Save {
                draft: rd,
                target,
                held: Some(held),
                status,
                turn: None,
                closed: false,
            }),
        );
        Ok(job)
    }

    /// The job stands beside the list, as it can outlive its draft.
    fn save_job(&self, ctx: &dyn Calls) -> Result<Rd, Error> {
        let list = self.state.borrow().list.ok_or(Error::Invalid)?;
        ctx.register(ME, ops::parent(ctx, list)?, None)
    }

    fn begin_save(
        &self,
        mut ctx: &dyn Calls,
        job: Rd,
        rd: Rd,
        revision: u64,
        target: Option<Rd>,
        check: Check,
    ) -> Result<Option<Job>, Error> {
        ctx.report(job, Flags::READ, &[])?;
        let h = self.handle(rd)?;
        let remote = match target {
            None => match check {
                Check::No => publish::Call(&mut ctx, h).start_save(revision)?,
                Check::Source => {
                    write_guard::Call(&mut ctx, h).start(revision)?
                }
                Check::Told(told) => {
                    write_guard::Call(&mut ctx, h).start_over(
                        write_guard::Over { expected: revision, told },
                    )?
                }
            },
            Some(target) => {
                publish::Call(&mut ctx, h).start_save_as(publish::SaveAs {
                    expected: revision,
                    target,
                    guarded: matches!(check, Check::Source),
                })?
            }
        };
        if remote == Rd::NONE {
            return Ok(None);
        }
        let host = self.host.upgrade().ok_or(Error::Gone)?;
        let opens = (!host.waits_bounded())
            .then(|| ctx.open(remote, Rights::READ))
            .transpose()?;
        Ok(Some((remote, opens)))
    }

    pub(super) fn saved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        self.own_save(rd);
        let (held, done) = match self.state.borrow().nodes.get(&rd) {
            Some(Node::Save(save)) if !save.closed => {
                (save.held, save.status.done)
            }
            _ => return Err(Error::Gone),
        };
        if let Some((_, held)) = held.filter(|_| !done) {
            let status: publish::Status = decode(&ops::read(
                ctx,
                held,
                0,
                reovim_text_api::SAVE_STATUS_BYTES,
            )?)?;
            self.finish_if_done(ctx, rd, status)?;
        }
        match self.state.borrow().nodes.get(&rd) {
            Some(Node::Save(save)) => Ok(part(&encode(&save.status), at, len)),
            _ => Err(Error::Gone),
        }
    }

    fn finish_if_done(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        status: publish::Status,
    ) -> Result<(), Error> {
        if status.done {
            self.finish_save(ctx, rd, status)?;
        }
        Ok(())
    }

    fn finish_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        mut status: publish::Status,
    ) -> Result<(), Error> {
        let (draft, target, revision) = match self.state.borrow().nodes.get(&rd)
        {
            Some(Node::Save(save)) => {
                (save.draft, save.target, save.status.revision)
            }
            _ => return Err(Error::Gone),
        };
        if status.revision != revision {
            return Err(Error::Invalid);
        }
        if status.error.is_empty()
            && let Err(error) = self.install_save(ctx, draft, target, revision)
        {
            status.error = alloc::format!("{error:?}");
            status.directory.clear();
            status.partial.clear();
        }
        self.save_finished(ctx, rd, status)
    }

    fn save_finished(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        status: publish::Status,
    ) -> Result<(), Error> {
        if let Some(Node::Save(save)) =
            self.state.borrow_mut().nodes.get_mut(&rd)
        {
            save.status = status;
        }
        ctx.changed(rd, Kind::Modify)
    }

    fn install_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Option<Rd>,
        revision: u64,
    ) -> Result<(), Error> {
        if let Some(target) = target {
            return self.install_as(ctx, rd, target, revision);
        }
        self.on(rd, |draft| draft.published(revision))??;
        ctx.changed(rd, Kind::Modify)
    }

    fn install_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
        revision: u64,
    ) -> Result<(), Error> {
        if self.on(rd, |draft| draft.source.is_none())? {
            return self.adopted(ctx, rd, target, revision);
        }
        if self.on(rd, |draft| draft.source == Some(target))? {
            self.on(rd, |draft| draft.published(revision))??;
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(())
    }

    /// The draft goes. Its save goes on for the draft of the Buffer that
    /// is written, which is another one where this draft is of a view.
    pub(super) fn close_saves(
        &self,
        ctx: &dyn Calls,
        draft: Rd,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .state
            .borrow()
            .nodes
            .iter()
            .filter_map(|(rd, node)| match node {
                Node::Save(save) if save.draft == draft => Some(*rd),
                _ => None,
            })
            .collect();
        for job in jobs {
            self.hand_on_save(ctx, job, draft)?;
        }
        Ok(())
    }

    fn hand_on_save(
        &self,
        ctx: &dyn Calls,
        job: Rd,
        draft: Rd,
    ) -> Result<(), Error> {
        let remote = match self.state.borrow().nodes.get(&job) {
            Some(Node::Save(save)) if !save.closed => save.remote(),
            _ => None,
        };
        let heir = remote
            .and_then(|remote| ops::parent(ctx, remote).ok())
            .and_then(|written| self.held(written))
            .filter(|heir| *heir != draft);
        let Some(heir) = heir else { return self.close_save(ctx, job) };
        if let Some(Node::Save(save)) =
            self.state.borrow_mut().nodes.get_mut(&job)
        {
            save.draft = heir;
        }
        Ok(())
    }

    pub(super) fn close_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        if self.close_owned_save(ctx, rd)? {
            return Ok(());
        }
        let save = self.state.borrow_mut().nodes.remove(&rd);
        if let Some(Node::Save(Save { held: Some((_, held)), .. })) = save {
            let _ = ops::close(ctx, held);
        }
        ctx.unregister(rd)
    }
}

impl write_guard::Api for Buffers {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, expected, None, Check::Source)
    }

    fn start_over(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: write_guard::Over,
    ) -> Result<Rd, Error> {
        let check = Check::Told(request.told);
        self.start_saving(ctx, rd, request.expected, None, check)
    }

    fn write_partial(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        request: write_guard::Partial,
    ) -> Result<Rd, Error> {
        write_guard::Call(&mut ctx, self.handle(rd)?).write_partial(request)
    }
}

impl publish::Api for Buffers {
    fn cancel(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        job: Rd,
    ) -> Result<bool, Error> {
        let mut state = self.state.borrow_mut();
        let Some(Node::Save(save)) = state.nodes.get_mut(&job) else {
            return Err(Error::Gone);
        };
        if save.draft != rd {
            return Err(Error::Invalid);
        }
        if save.closed || save.status.done {
            return Ok(false);
        }
        let remote = match save.held {
            Some((remote, _)) => Some(remote),
            None => save.turn.as_mut().ok_or(Error::Busy)?.cancel()?,
        };
        let mut status = save.status.clone();
        drop(state);
        if remote.is_some()
            && self.host.upgrade().is_some_and(|host| host.in_frame())
        {
            return Err(Error::Busy);
        }
        if let Some(remote) = remote
            && !publish::Call(&mut ctx, self.handle(rd)?).cancel(remote)?
        {
            return Ok(false);
        }
        status.done = true;
        status.error = reovim_text_api::SAVE_CANCELLED.into();
        self.save_finished(ctx, job, status)?;
        Ok(true)
    }

    fn start_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.start_saving(ctx, rd, expected, None, Check::No)
    }

    fn start_save_as(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: publish::SaveAs,
    ) -> Result<Rd, Error> {
        let check = if request.guarded { Check::Source } else { Check::No };
        let target = Some(request.target);
        self.start_saving(ctx, rd, request.expected, target, check)
    }

    fn save(&self, mut ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        self.writable(rd)?;
        self.saving_idle(ctx, rd)?;
        self.all_flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        publish::Call(&mut ctx, h).save()?;
        self.published(ctx, rd)
    }

    fn save_as(
        &self,
        mut ctx: &dyn Calls,
        rd: Rd,
        target: Rd,
    ) -> Result<(), Error> {
        if self.disposable(ctx, rd) {
            return Err(Error::Unsupported);
        }
        self.writable(rd)?;
        self.saving_idle(ctx, rd)?;
        self.all_flushed(ctx, rd)?;
        let h = self.handle(rd)?;
        publish::Call(&mut ctx, h).save_as(target)?;
        self.adopted(ctx, rd, target, self.on(rd, |draft| draft.revision())??)
    }
}
