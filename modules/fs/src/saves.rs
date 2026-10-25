//! A job read is the filesystem's explicit completion pump.

use super::{
    Calls, DriverId, Error, Flags, Fs, Kind, Rd, String, Vec, format, host,
    map, store,
};
use reovim_kernel_interface::part;
use reovim_sdk::{encode, ops};

const MAX_SAVES: usize = 64;

pub struct Save {
    source: Rd,
    path: String,
    writer: host::Replacement,
    status: store::Status,
}

impl store::Api for Fs {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::NoSpace);
        }
        let path = self.check(ctx, rd)?;
        self.idle(ctx, &path)?;
        let job = ctx.register(DriverId(0), ops::parent(ctx, rd)?, None)?;
        let started = self.begin(ctx, job, rd, path, bytes);
        if started.is_err() {
            let _ = ctx.unregister(job);
        }
        started.map(|()| job)
    }
}

impl Fs {
    fn begin(
        &self,
        ctx: &dyn Calls,
        job: Rd,
        source: Rd,
        path: String,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        ctx.report(job, Flags::READ, &[])?;
        let writer = host::start_replace(&path, bytes).map_err(map)?;
        let status = store::Status { done: false, error: String::new() };
        self.saves
            .borrow_mut()
            .insert(job, Save { source, path, writer, status });
        Ok(())
    }

    pub(super) fn idle(
        &self,
        ctx: &dyn Calls,
        path: &str,
    ) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .saves
            .borrow()
            .iter()
            .filter(|(_, save)| save.path == path && !save.status.done)
            .map(|(rd, _)| *rd)
            .collect();
        for job in jobs {
            self.saved(ctx, job, 0, 0)?;
        }
        if self
            .saves
            .borrow()
            .values()
            .any(|save| save.path == path && !save.status.done)
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(super) fn saved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut saves = self.saves.borrow_mut();
        let save = saves.get_mut(&rd).ok_or(Error::Gone)?;
        let result = (!save.status.done).then(|| save.writer.poll()).flatten();
        if let Some(result) = result {
            save.status.done = true;
            save.status.error = result
                .err()
                .map_or_else(String::new, |error| format!("{:?}", map(error)));
        }
        let source = save.source;
        let path = save.path.clone();
        let bytes = part(&encode(&save.status), at, len);
        drop(saves);
        if result == Some(Ok(())) {
            self.source_saved(ctx, source, &path)?;
        }
        if result.is_some() {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes)
    }
    fn source_saved(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        path: &str,
    ) -> Result<(), Error> {
        let mtime = host::stat(path).ok().map(|s| s.mtime);
        if let Some(node) = self.nodes.borrow_mut().get_mut(&source) {
            node.seen = mtime;
        }
        ctx.changed(source, Kind::Modify)
    }
}
