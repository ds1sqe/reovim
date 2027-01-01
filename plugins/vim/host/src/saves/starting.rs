//! A write that goes past the Client's drafts asks the server for its
//! job. A server that has no room now is asked again on later frames.
use super::copies::CopyJob;
use super::{
    Calls, Content, E212, Editor, Error, Handle, Rd, Rights, String, Vec,
    file_error, format, ops, store, write_guard,
};
use crate::clock_now;
use alloc::boxed::Box;
use core::cell::Cell;
use reovim_kernel_interface::Hash;
use reovim_text_api::{SAVE_RETRY, publish};

/// Asks for the job once. `Busy` means that nothing started. After
/// `Cancelled` the server may have started it, and the next call asks for
/// that answer.
pub(super) type Start = Box<dyn Fn(&dyn Calls) -> Result<Begun, Error>>;

/// A write without its job, and the clock before which nobody asks.
pub(super) struct Later {
    start: Start,
    due: u64,
    /// The server may have started it already.
    pub sent: bool,
}

impl Later {
    fn new(ctx: &dyn Calls, start: Start, sent: bool) -> Self {
        // Without a clock every turn asks.
        let due = clock_now(ctx).map_or(0, |now| now + SAVE_RETRY);
        Self { start, due, sent }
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

/// The job that `ask` starts. Once it is known only its handle is asked for.
fn watched(ask: impl Fn(&dyn Calls) -> Result<Rd, Error> + 'static) -> Start {
    let known = Cell::new(None);
    Box::new(move |ctx| {
        let job = known.get().map_or_else(|| ask(ctx), Ok)?;
        known.set(Some(job));
        let held = ops::watch(ctx, job).map_err(|error| match error {
            Error::Busy => Error::Cancelled,
            error => error,
        })?;
        Ok(Begun { job, held, copy: None })
    })
}

/// With `!` a change on the disk is written over at the version `told`.
pub fn start_source(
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

/// The refusal of an ask that does no harm if it was done and is asked
/// for again.
pub fn repeatable(error: Error) -> Error {
    if error == Error::Cancelled { Error::Busy } else { error }
}

/// Lines that replace the file of the Buffer behind `h`, which is `Stale`
/// where the file has changed past the version `told`.
pub(super) fn partial(h: Handle, told: u64, bytes: Vec<u8>) -> Start {
    watched(move |mut ctx| {
        let bytes = bytes.clone();
        let request = write_guard::Partial { told, bytes };
        match write_guard::Call(&mut ctx, h).write_partial(request) {
            Ok(Rd::NONE) => Err(Error::Stale),
            job => job,
        }
    })
}

/// Lines that replace another file, one of the version `expected` alone if
/// that is given.
pub(super) fn whole(
    target: Rd,
    expected: Option<u64>,
    bytes: Vec<u8>,
) -> Start {
    let asked = Cell::new(None);
    watched(move |mut ctx| {
        let before = asked.take();
        let open = || ctx.open(target, Rights::WRITE);
        let h = before.map_or_else(open, Ok)?;
        let bytes = bytes.clone();
        let job = match expected {
            None => store::Call(&mut ctx, h).start(bytes),
            Some(expected) => store::guarded::Call(&mut ctx, h)
                .start(store::guarded::Replace { expected, bytes }),
        };
        match job {
            // The answer comes to this handle.
            Err(Error::Cancelled) => asked.set(Some(h)),
            Err(Error::Busy) if before.is_some() => asked.set(before),
            _ => drop(ops::close(ctx, h)),
        }
        job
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
                Err(Later::new(ctx, start, false))
            }
            Err(Error::Cancelled) => {
                self.draining.set(true);
                Err(Later::new(ctx, start, true))
            }
            Err(Error::Stale) if matches!(content, Content::Partial(_)) => {
                let named = self.named(ctx, target, content);
                let cause = reovim_text_api::SOURCE_CHANGED;
                self.told_by(ctx, (target, content), cause);
                return self.refused_with(ctx, file_error(&named, cause));
            }
            Err(error) => return self.refused_save(ctx, error),
        };
        let lost = begun.as_ref().is_err_and(|later| later.sent);
        self.track(ctx, begun, content, target, made);
        if lost && self.unanswered(ctx) {
            return self.start_unheard(ctx);
        }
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
        let Some(Later { start, sent, .. }) = later else { return Ok(true) };
        let begun = start(ctx);
        let mut write = self.writing.take().ok_or(Error::Closed)?;
        match begun {
            Ok(Begun { job, held, copy }) => {
                (write.job, write.held, write.copy) = (job, held, copy);
            }
            Err(Error::Busy) => {
                write.start = Some(Later::new(ctx, start, sent));
            }
            Err(Error::Cancelled) => {
                write.start = Some(Later::new(ctx, start, true));
            }
            Err(Error::Stale)
                if matches!(write.content, Content::Partial(_)) =>
            {
                let cause = reovim_text_api::SOURCE_CHANGED;
                self.told_by(ctx, (write.target, write.content), cause);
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
