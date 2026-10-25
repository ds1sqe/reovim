//! Reading a save job pumps source completion and publishes its snapshot.

use super::{
    Calls, DriverId, Error, Flags, Handle, Kind, Node, Rd, Rights, Text, Vec,
    part, publish,
};
use reovim_sdk::{decode, encode, ops, store};

const MAX_SAVES: usize = 64;

pub struct Save {
    buffer: Rd,
    target: Rd,
    adopt: bool,
    publish: bool,
    pub(super) held: Handle,
    status: publish::Status,
}

impl Text {
    pub(super) fn saving_idle(
        &self,
        ctx: &dyn Calls,
        buffer: Rd,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .saves
            .borrow()
            .iter()
            .filter(|(_, job)| job.buffer == buffer && !job.status.done)
            .map(|(rd, _)| *rd)
            .collect();
        for job in jobs {
            self.saved(ctx, job, 0, 0)?;
        }
        if self
            .saves
            .borrow()
            .values()
            .any(|job| job.buffer == buffer && !job.status.done)
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(super) fn start_saving(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        target: Option<Rd>,
    ) -> Result<Rd, Error> {
        self.saving_idle(ctx, rd)?;
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::NoSpace);
        }
        let state = self.state.borrow();
        let Some(Node::Buffer { source, history }) = state.nodes.get(&rd)
        else {
            return Err(Error::Unsupported);
        };
        let revision = history.head();
        if expected != 0 && expected != revision {
            return Err(Error::Stale);
        }
        let target = target.or(*source).ok_or(Error::Invalid)?;
        let adopt = source.is_none() && !state.opened.contains_key(&target);
        let publish = *source == Some(target) || adopt;
        let bytes = history.draft()?.to_vec();
        drop(state);
        let job = ctx.register(DriverId(0), rd, None)?;
        let started = Self::begin_save(ctx, job, target, bytes);
        let held = match started {
            Ok(held) => held,
            Err(error) => {
                let _ = ctx.unregister(job);
                return Err(error);
            }
        };
        let status = publish::Status {
            done: false,
            error: alloc::string::String::new(),
            revision,
        };
        self.saves.borrow_mut().insert(
            job,
            Save { buffer: rd, target, adopt, publish, held, status },
        );
        Ok(job)
    }

    fn begin_save(
        mut ctx: &dyn Calls,
        job: Rd,
        target: Rd,
        bytes: Vec<u8>,
    ) -> Result<Handle, Error> {
        ctx.report(job, Flags::READ, &[])?;
        let h = ctx.open(target, Rights::WRITE)?;
        let result = store::Call(&mut ctx, h).start(bytes);
        let _ = ops::close(ctx, h);
        ctx.open(result?, Rights::READ)
    }

    pub(super) fn saved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let (held, done) = self
            .saves
            .borrow()
            .get(&rd)
            .map(|save| (save.held, save.status.done))
            .ok_or(Error::Gone)?;
        if !done {
            let status: store::Status = decode(&ops::read(ctx, held, 0, 128)?)?;
            self.finish_if_done(ctx, rd, status)?;
        }
        let saves = self.saves.borrow();
        let save = saves.get(&rd).ok_or(Error::Gone)?;
        Ok(part(&encode(&save.status), at, len))
    }

    fn finish_if_done(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        status: store::Status,
    ) -> Result<(), Error> {
        if status.done {
            self.finish_save(ctx, rd, status.error)?;
        }
        Ok(())
    }

    fn finish_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        error: alloc::string::String,
    ) -> Result<(), Error> {
        let mut save =
            self.saves.borrow_mut().remove(&rd).ok_or(Error::Gone)?;
        let mut error = error;
        if error.is_empty()
            && let Err(failure) = self.install_save(ctx, &save)
        {
            error = alloc::format!("{failure:?}");
        }
        save.status.done = true;
        save.status.error = error;
        self.saves.borrow_mut().insert(rd, save);
        ctx.changed(rd, Kind::Modify)
    }

    fn install_save(&self, ctx: &dyn Calls, save: &Save) -> Result<(), Error> {
        if !save.publish {
            return Ok(());
        }
        if save.adopt && self.state.borrow().opened.contains_key(&save.target) {
            return Err(Error::Stale);
        }
        if save.adopt {
            self.add(
                ctx,
                save.buffer,
                "source",
                Flags::READ,
                &[],
                Node::Pointer(save.target),
            )?;
        }
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { source, history }) =
            state.nodes.get_mut(&save.buffer)
        else {
            return Err(Error::Gone);
        };
        history.publish(save.status.revision)?;
        if save.adopt {
            *source = Some(save.target);
            state.opened.insert(save.target, save.buffer);
        }
        drop(state);
        ctx.changed(save.buffer, Kind::Modify)
    }
}
