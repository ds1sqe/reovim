//! Resource lifetime and process-shaped operations for one owned grep.

use super::Directory;
use crate::Coreutils;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::RefCell;
use reovim_kernel_interface::{Calls, DriverId, Error, Flags, Rd};
use reovim_sdk::command_stream::{self, Read, Status};

#[derive(Default)]
pub struct Streams(RefCell<BTreeMap<Rd, Owned>>);

struct Owned {
    readers: u64,
    epoch: u64,
    busy: bool,
    status: Status,
    progress: Rd,
    job: Option<Directory>,
}

impl Streams {
    pub fn create(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        mut job: Directory,
    ) -> Result<Rd, Error> {
        let result = self.register(ctx, parent);
        let rd = match result {
            Ok(rd) => rd,
            Err(error) => {
                job.close(ctx);
                return Err(error);
            }
        };
        self.0.borrow_mut().insert(
            rd,
            Owned {
                readers: 0,
                epoch: 0,
                busy: false,
                status: Status::Running,
                progress: job.progress,
                job: Some(job),
            },
        );
        Ok(rd)
    }

    fn register(&self, ctx: &dyn Calls, parent: Rd) -> Result<Rd, Error> {
        if self.0.borrow().len() >= 64 {
            return Err(Error::NoSpace);
        }
        let rd = ctx.register(DriverId(0), parent, None)?;
        let result = ctx.report(
            rd,
            Flags::READ.union(Flags::WRITE),
            &[command_stream::decl()],
        );
        result.inspect_err(|_| {
            let _ = ctx.unregister(rd);
        })?;
        Ok(rd)
    }

    pub fn open(&self, rd: Rd) -> Result<(), Error> {
        let mut streams = self.0.borrow_mut();
        let Some(owned) = streams.get_mut(&rd) else { return Ok(()) };
        owned.readers = owned.readers.checked_add(1).ok_or(Error::NoSpace)?;
        Ok(())
    }

    pub fn close(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut streams = self.0.borrow_mut();
        let Some(owned) = streams.get_mut(&rd) else { return Ok(()) };
        owned.readers = owned.readers.saturating_sub(1);
        if owned.readers != 0 {
            return Ok(());
        }
        let mut owned = streams.remove(&rd).ok_or(Error::Closed)?;
        drop(streams);
        if let Some(job) = &mut owned.job {
            job.close(ctx);
        }
        ctx.unregister(rd)
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: &command_stream::Request,
        position: Option<u64>,
    ) -> Result<Read, Error> {
        if request.len == 0 || request.len > command_stream::CHUNK {
            return Err(Error::Invalid);
        }
        let (job, epoch) = self.take(rd)?;
        let Some(mut job) = job else {
            self.idle(rd);
            return Ok(Read::Eof);
        };
        let result = job.read(ctx, request.stream, request.len, position);
        let mut streams = self.0.borrow_mut();
        let current = streams.get_mut(&rd).filter(|o| o.epoch == epoch);
        let Some(owned) = current else {
            drop(streams);
            job.close(ctx);
            return Err(Error::Closed);
        };
        owned.busy = false;
        owned.status = job.status;
        owned.job = Some(job);
        result
    }

    pub fn bytes(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        if !self.0.borrow().contains_key(&rd) {
            return Err(Error::Unsupported);
        }
        let request = command_stream::Request {
            stream: command_stream::Stream::Out,
            len: u32::try_from(len).map_err(|_| Error::Invalid)?,
        };
        match self.read(ctx, rd, &request, Some(at))? {
            Read::Pending => Err(Error::Busy),
            Read::Data(bytes) => Ok(bytes),
            Read::Eof => Ok(Vec::new()),
        }
    }

    fn take(&self, rd: Rd) -> Result<(Option<Directory>, u64), Error> {
        let mut streams = self.0.borrow_mut();
        let owned = streams.get_mut(&rd).ok_or(Error::Closed)?;
        if owned.busy {
            return Err(Error::Busy);
        }
        owned.busy = true;
        Ok((owned.job.take(), owned.epoch))
    }

    fn idle(&self, rd: Rd) {
        if let Some(owned) = self.0.borrow_mut().get_mut(&rd) {
            owned.busy = false;
        }
    }
}

impl command_stream::Api for Coreutils {
    fn read(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: command_stream::Request,
    ) -> Result<Read, Error> {
        self.streams.read(ctx, rd, &request, None)
    }

    fn wait(&self, _: &dyn Calls, rd: Rd) -> Result<Status, Error> {
        self.streams.0.borrow().get(&rd).map(|o| o.status).ok_or(Error::Closed)
    }

    fn cancel(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut streams = self.streams.0.borrow_mut();
        let owned = streams.get_mut(&rd).ok_or(Error::Closed)?;
        owned.epoch = owned.epoch.checked_add(1).ok_or(Error::NoSpace)?;
        if owned.status == Status::Running {
            owned.status = Status::Failed(
                reovim_kernel_interface::process::Error::Cancelled,
            );
        }
        owned.progress = Rd(0);
        owned.busy = false;
        let mut job = owned.job.take();
        drop(streams);
        if let Some(job) = &mut job {
            job.close(ctx);
        }
        Ok(())
    }

    fn progress(&self, _: &dyn Calls, rd: Rd) -> Result<Vec<Rd>, Error> {
        let streams = self.streams.0.borrow();
        let owned = streams.get(&rd).ok_or(Error::Closed)?;
        Ok((owned.progress != Rd(0))
            .then_some(owned.progress)
            .into_iter()
            .collect())
    }
}
