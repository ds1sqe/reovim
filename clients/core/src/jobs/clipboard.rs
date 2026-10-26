//! Clipboard operations use the same observed job records as owned work.

use alloc::{format, string::String};
use reovim_client_api::clipboard;
use reovim_sdk::{cell, ops, walk::ROOT};

use super::{Calls, Error, Jobs, Kind, ModuleId, Rd, Vec};

impl Jobs {
    pub(crate) fn bind_clipboard(&self, clip: crate::Clip) {
        *self.clipboard.borrow_mut() = Some(clip);
    }

    pub(crate) fn module(&self, module: ModuleId) {
        self.module.set(Some(module));
    }

    fn start_clipboard(
        &self,
        ctx: &dyn Calls,
        write: bool,
        input: Vec<u8>,
    ) -> Result<Rd, Error> {
        if self.running.borrow().len() >= 64 {
            return Err(Error::NoSpace);
        }
        let work = self
            .clipboard
            .borrow()
            .as_ref()
            .ok_or(Error::Unsupported)?
            .start(write, input)?;
        self.record(ctx, work, true)
    }

    pub(crate) fn read_clipboard(
        &self,
        ctx: &dyn Calls,
    ) -> Result<Vec<u8>, Error> {
        let rd = if let Some(rd) = self.legacy_read.get() {
            rd
        } else {
            let rd = self.start_clipboard(ctx, false, Vec::new())?;
            self.legacy_read.set(Some(rd));
            rd
        };
        let (status, _) = self.polled(rd)?;
        if !status.done {
            return Err(Error::Busy);
        }
        self.warn(ctx, rd, &status.error);
        self.legacy_read.set(None);
        self.running.borrow_mut().remove(&rd);
        ctx.unregister(rd)?;
        if status.error.is_empty() {
            Ok(status.output)
        } else {
            Err(named_error(&status.error))
        }
    }

    pub(crate) fn write_clipboard(
        &self,
        ctx: &dyn Calls,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let rd = self.start_clipboard(ctx, true, bytes.to_vec())?;
        self.legacy_writes.borrow_mut().push(rd);
        self.step_one(ctx, rd);
        Ok(())
    }

    pub(crate) fn step(&self, host: &crate::Host) {
        let Some(module) = self.module.get() else { return };
        let ctx = host.calls(module);
        let writes = self.legacy_writes.borrow();
        let mut jobs: Vec<Rd> = self
            .running
            .borrow()
            .iter()
            .filter_map(|(rd, job)| {
                let active = !job.status.done
                    || writes.contains(rd)
                    || (!job.status.error.is_empty() && !job.warned);
                (job.clipboard && active).then_some(*rd)
            })
            .collect();
        drop(writes);
        if jobs.is_empty() {
            return;
        }
        let offset = self.clipboard_cursor.get() % jobs.len();
        self.clipboard_cursor.set(offset + 4);
        jobs.rotate_left(offset);
        for rd in jobs.into_iter().take(4) {
            self.step_one(&ctx, rd);
        }
    }

    fn step_one(&self, ctx: &dyn Calls, rd: Rd) {
        let Ok((status, changed)) = self.polled(rd) else { return };
        if changed {
            let _ = ctx.changed(rd, Kind::Modify);
        }
        if !status.done {
            return;
        }
        self.warn(ctx, rd, &status.error);
        if self.legacy_writes.borrow().contains(&rd) {
            self.legacy_writes.borrow_mut().retain(|job| *job != rd);
            self.running.borrow_mut().remove(&rd);
            let _ = ctx.unregister(rd);
        }
    }

    pub(super) fn warn(&self, ctx: &dyn Calls, rd: Rd, error: &str) {
        if error.is_empty() {
            return;
        }
        let mut jobs = self.running.borrow_mut();
        let Some(job) = jobs.get_mut(&rd) else { return };
        if job.warned || !job.clipboard {
            return;
        }
        job.warned = true;
        drop(jobs);
        let log = cell::resolve(ctx, ROOT, "/sys/log");
        if let Ok(log) = log {
            let text = format!("<4>clipboard: {error}").into_bytes();
            let _ = ops::put(ctx, log, text);
        }
    }
}

impl clipboard::Api for Jobs {
    fn start_read(&self, ctx: &dyn Calls, _: Rd) -> Result<Rd, Error> {
        self.start_clipboard(ctx, false, Vec::new())
    }

    fn start_write(
        &self,
        ctx: &dyn Calls,
        _: Rd,
        text: String,
    ) -> Result<Rd, Error> {
        self.start_clipboard(ctx, true, text.into_bytes())
    }
}

fn named_error(name: &str) -> Error {
    match name {
        "unsupported" => Error::Unsupported,
        "denied" => Error::Denied,
        "invalid" => Error::Invalid,
        "stale" => Error::Stale,
        "closed" => Error::Closed,
        "no space" => Error::NoSpace,
        "gone" => Error::Gone,
        "cancelled" => Error::Cancelled,
        _ => Error::Busy,
    }
}
