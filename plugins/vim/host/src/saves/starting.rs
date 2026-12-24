//! A write that goes past the Client's drafts asks the server for its
//! job. A server that has no room now is asked again on later frames.
use super::copies::CopyJob;
use super::{
    Calls, Content, E212, Editor, Error, Handle, Rd, Rights, String, Vec,
    file_error, format, ops, store, write_guard,
};
use crate::clock_now;
use alloc::boxed::Box;
use reovim_kernel_interface::Hash;
use reovim_text_api::{SAVE_RETRY, publish};

/// Asks for the job once. `Busy` means that nothing started.
pub(super) type Start = Box<dyn Fn(&dyn Calls) -> Result<Begun, Error>>;

/// A write without its job, and the clock before which nobody asks.
pub(super) struct Later {
    start: Start,
    due: u64,
}

impl Later {
    fn new(ctx: &dyn Calls, start: Start) -> Self {
        // Without a clock every turn asks.
        let due = clock_now(ctx).map_or(0, |now| now + SAVE_RETRY);
        Self { start, due }
    }
}

pub(super) struct Begun {
    pub job: Rd,
    pub held: Handle,
    pub copy: Option<CopyJob>,
}

impl Begun {
    pub const NONE: Self = Self { job: Rd::NONE, held: Handle(0), copy: None };
}

fn watched(ctx: &dyn Calls, job: Rd) -> Result<Begun, Error> {
    Ok(Begun { job, held: ops::watch(ctx, job)?, copy: None })
}

/// With `!` a change on the disk is written over at the version `told`.
pub(super) fn start_source(
    mut ctx: &dyn Calls,
    h: Handle,
    apis: &[Hash],
    (bang, told): (bool, u64),
) -> Result<Rd, Error> {
    if !apis.contains(&write_guard::hash()) {
        return publish::Call(&mut ctx, h).start_save(0);
    }
    let mut guard = write_guard::Call(&mut ctx, h);
    if bang {
        guard.start_over(write_guard::Over { expected: 0, told })
    } else {
        guard.start(0)
    }
}

/// Lines that replace the file of the Buffer behind `h`, which is `Stale`
/// where the file has changed past the version `told`.
pub(super) fn partial(h: Handle, told: u64, bytes: Vec<u8>) -> Start {
    Box::new(move |mut ctx| {
        let request = write_guard::Partial { told, bytes: bytes.clone() };
        match write_guard::Call(&mut ctx, h).write_partial(request)? {
            Rd::NONE => Err(Error::Stale),
            job => watched(ctx, job),
        }
    })
}

/// Lines that replace another file.
pub(super) fn whole(target: Rd, bytes: Vec<u8>) -> Start {
    Box::new(move |mut ctx| {
        let h = ctx.open(target, Rights::WRITE)?;
        let job = store::Call(&mut ctx, h).start(bytes.clone());
        let _ = ops::close(ctx, h);
        watched(ctx, job?)
    })
}

impl Editor {
    pub(super) fn begin(
        &self,
        ctx: &dyn Calls,
        start: Start,
        content: Content,
        target: Option<Rd>,
        made: Option<String>,
    ) -> Result<bool, Error> {
        self.save_started(ctx)?;
        let begun = match start(ctx) {
            Ok(begun) => Ok(begun),
            Err(Error::Busy) if !self.unanswered(ctx) => {
                self.draining.set(true);
                Err(Later::new(ctx, start))
            }
            Err(Error::Stale) if matches!(content, Content::Partial) => {
                let named = self.named(ctx, target, content);
                let cause = reovim_text_api::SOURCE_CHANGED;
                let _ = self.tells(ctx, self.stay()?.draft);
                return self.refused_with(ctx, file_error(&named, cause));
            }
            Err(error) => return self.refused_save(ctx, error),
        };
        self.track(ctx, begun, content, target, made);
        Ok(true)
    }

    /// A save refused as the file has changed, or as `Stale` where its
    /// old bytes are gone: no `!` helps there.
    pub(super) fn start_or_lost(
        &self,
        ctx: &dyn Calls,
        started: Result<Rd, Error>,
        content: Content,
    ) -> Result<Result<Rd, Error>, Error> {
        if let (Ok(Rd::NONE), Content::Buffer(draft)) = (&started, content)
            && self.lost(ctx, draft)?
        {
            return Ok(Err(Error::Stale));
        }
        Ok(started)
    }

    /// Whether the running write has its job, asking again for one.
    pub(super) fn started(&self, ctx: &dyn Calls) -> Result<bool, Error> {
        let due = self
            .writing
            .borrow()
            .as_ref()
            .and_then(|write| Some(write.start.as_ref()?.due));
        let Some(due) = due else { return Ok(true) };
        if clock_now(ctx).is_ok_and(|now| now < due) {
            return Ok(false);
        }
        let later = self
            .writing
            .borrow_mut()
            .as_mut()
            .and_then(|write| write.start.take());
        let Some(Later { start, .. }) = later else { return Ok(true) };
        let begun = start(ctx);
        let mut write = self.writing.take().ok_or(Error::Closed)?;
        match begun {
            Ok(Begun { job, held, copy }) => {
                (write.job, write.held, write.copy) = (job, held, copy);
            }
            Err(Error::Busy) => {
                write.start = Some(Later::new(ctx, start));
            }
            Err(Error::Stale) if matches!(write.content, Content::Partial) => {
                let cause = reovim_text_api::SOURCE_CHANGED;
                let error = file_error(&write.named, cause);
                return self.failed_job(ctx, write, error).map(|()| false);
            }
            Err(error) => {
                let error = format!("{E212}: {error:?}");
                return self.failed_job(ctx, write, error).map(|()| false);
            }
        }
        let started = write.start.is_none();
        self.writing.replace(Some(write));
        Ok(started)
    }
}
