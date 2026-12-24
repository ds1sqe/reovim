//! Writer wakes and job reads advance the same captured save.

use super::{
    Calls, DriverId, Error, Flags, Handle, Kind, Node, Rd, Rights, Text, Vec,
    part, publish,
};
use reovim_sdk::store::guarded;
use reovim_sdk::{decode, encode, ops, store};

mod stream;
use crate::{pieces::Pieces, resident::EAGER_BYTES};
use alloc::rc::Rc;
use core::cell::RefCell;
use stream::Stream;

const MAX_SAVES: usize = 64;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Finish {
    Copy,
    Partial,
    Publish,
    Adopt,
}

pub struct Save {
    pub buffer: Rd,
    target: Rd,
    finish: Finish,
    pub(super) held: Option<Handle>,
    stream: Option<Rc<RefCell<Stream>>>,
    charge: usize,
    /// Its reader is gone. The save ends all the same, and then goes too.
    unread: bool,
    status: publish::Status,
}

impl Text {
    pub(super) fn cancel_save(
        &self,
        ctx: &dyn Calls,
        buffer: Rd,
        job: Rd,
    ) -> Result<bool, Error> {
        // The same owner pumps and seals the stream. No turn or call
        // may separate the seal check from taking the job out of play.
        let saves = self.saves.borrow();
        let save = saves.get(&job).ok_or(Error::Gone)?;
        if save.buffer != buffer {
            return Err(Error::Invalid);
        }
        let Some(stream) = &save.stream else { return Ok(false) };
        if stream.try_borrow().map_err(|_| Error::Busy)?.sealed {
            return Ok(false);
        }
        drop(saves);
        let cancelled = store::Status {
            done: true,
            error: reovim_text_api::SAVE_CANCELLED.into(),
            directory: alloc::string::String::new(),
            partial: alloc::string::String::new(),
        };
        self.finish_save(ctx, job, cancelled)?;
        Ok(true)
    }

    /// Advance each running save on a writer wake: a stream by one part,
    /// and the Buffer learns of one that ended even if nobody reads its
    /// job. A single notification can cover several writers. Use this
    /// Module's own calls. Write failures stay in the job for its reader.
    ///
    /// ```
    /// use std::rc::Rc;
    /// use reovim_kernel_runtime::{Heap, Kernel, Limits};
    /// use reovim_module_text::Text;
    /// let kernel = Kernel::new(
    ///     reovim_host::clock::now, Heap::default, Limits::default(),
    /// );
    /// let text = Rc::new(Text::new());
    /// let id = kernel
    ///     .load("text", text.clone(), vec![text.clone()])
    ///     .unwrap();
    /// assert_eq!(text.pump_saves(&kernel.calls(id)), Ok(()));
    /// ```
    ///
    /// # Errors
    /// A job disappeared or the Kernel refused its change notification.
    pub fn pump_saves(&self, ctx: &dyn Calls) -> Result<(), Error> {
        let jobs: Vec<_> = self
            .saves
            .borrow()
            .iter()
            .filter(|(_, job)| !job.status.done)
            .map(|(rd, _)| *rd)
            .collect();
        for job in jobs {
            self.step_save(ctx, job)?;
        }
        Ok(())
    }

    /// The revisions of `buffer` that stay beside head and published:
    /// what its running saves will publish and what its links'
    /// handles were opened on.
    pub(super) fn kept(&self, buffer: Rd) -> Vec<u64> {
        let saves = self.saves.borrow();
        let running = saves
            .values()
            .filter(|job| job.buffer == buffer && !job.status.done);
        let saving = running.map(|job| job.status.revision);
        saving.chain(self.state.borrow().opened_on(buffer)).collect()
    }

    /// Whether a running save takes the head of `buffer` to its source.
    pub(super) fn going_out(&self, buffer: Rd) -> bool {
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&buffer)
        else {
            return false;
        };
        self.saves.borrow().values().any(|job| {
            job.buffer == buffer
                && !job.status.done
                && matches!(job.finish, Finish::Publish | Finish::Adopt)
                && job.status.revision == history.head()
        })
    }

    pub(super) fn saving_idle(
        &self,
        ctx: &dyn Calls,
        buffer: Rd,
    ) -> Result<(), Error> {
        if self.refreshing(buffer) {
            return Err(Error::Busy);
        }
        let jobs: Vec<_> = self
            .saves
            .borrow()
            .iter()
            .filter(|(_, job)| job.buffer == buffer && !job.status.done)
            .map(|(rd, _)| *rd)
            .collect();
        for job in jobs {
            self.step_save(ctx, job)?;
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
        // The one version of the target that may be written over, if any
        // other is to be refused.
        (target, version): (Option<Rd>, Option<u64>),
        partial: Option<Vec<u8>>,
    ) -> Result<Rd, Error> {
        self.saving_idle(ctx, rd)?;
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::Busy);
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
        let finish = match *source {
            _ if partial.is_some() => Finish::Partial,
            Some(over) if over == target => Finish::Publish,
            None if !state.loaded(target) => Finish::Adopt,
            _ => Finish::Copy,
        };
        let (bytes, stream) = partial.map_or_else(
            || Self::capture(history),
            |bytes| Ok((bytes, None)),
        )?;
        let cost = stream.as_ref().map_or(0, |stream| stream.charge);
        drop(state);
        if finish != Finish::Partial {
            self.validate_input(ctx, rd)?;
        }
        // A full budget must not refuse to write what it already holds:
        // a save takes what is left for its one chunk and range list.
        let charge = {
            let charge = cost.min(self.left());
            self.state.borrow_mut().held += charge;
            charge
        };
        let started =
            Self::start_job(ctx, rd, (target, version), bytes, stream.as_ref());
        let (job, held) = match started {
            Ok(job) => job,
            Err(error) => {
                self.state.borrow_mut().held -= charge;
                return Err(error);
            }
        };
        let status = publish::Status {
            directory: alloc::string::String::new(),
            partial: alloc::string::String::new(),
            done: false,
            error: alloc::string::String::new(),
            revision,
        };
        self.saves.borrow_mut().insert(
            job,
            Save {
                buffer: rd,
                target,
                finish,
                held: Some(held),
                stream: stream.map(|stream| Rc::new(RefCell::new(stream))),
                charge,
                unread: false,
                status,
            },
        );
        Ok(job)
    }

    pub(super) fn read_only_job(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::Busy);
        }
        let state = self.state.borrow();
        let Some(Node::Buffer { source: Some(target), history }) =
            state.nodes.get(&rd)
        else {
            return Err(Error::Unsupported);
        };
        let revision = history.head();
        if expected != 0 && expected != revision {
            return Err(Error::Stale);
        }
        let job = ctx.register(DriverId(0), rd, None)?;
        if let Err(error) = ctx.report(job, Flags::READ, &[]) {
            let _ = ctx.unregister(job);
            return Err(error);
        }
        let status = publish::Status {
            directory: alloc::string::String::new(),
            partial: alloc::string::String::new(),
            done: true,
            error: reovim_text_api::SOURCE_READ_ONLY.into(),
            revision,
        };
        self.saves.borrow_mut().insert(
            job,
            Save {
                buffer: rd,
                target: *target,
                finish: Finish::Publish,
                held: None,
                stream: None,
                charge: 0,
                unread: false,
                status,
            },
        );
        Ok(job)
    }

    fn capture(
        history: &crate::states::History,
    ) -> Result<(Vec<u8>, Option<Stream>), Error> {
        if let Some(pieces) = history.pieces() {
            return Ok((Vec::new(), Some(Stream::new(pieces))));
        }
        let bytes = history.draft()?.to_vec();
        if bytes.len() as u64 <= EAGER_BYTES {
            return Ok((bytes, None));
        }
        // More than a store takes at once: a text that grew past what
        // opens as one is written in parts, as the larger files are.
        Ok((Vec::new(), Some(Stream::new(&Pieces::whole(bytes)))))
    }

    fn start_job(
        ctx: &dyn Calls,
        buffer: Rd,
        target: (Rd, Option<u64>),
        bytes: Vec<u8>,
        stream: Option<&Stream>,
    ) -> Result<(Rd, Handle), Error> {
        let job = ctx.register(DriverId(0), buffer, None)?;
        match Self::begin_save(ctx, job, target, bytes, stream) {
            Ok(held) => Ok((job, held)),
            Err(error) => {
                let _ = ctx.unregister(job);
                Err(error)
            }
        }
    }

    fn begin_save(
        mut ctx: &dyn Calls,
        job: Rd,
        (target, version): (Rd, Option<u64>),
        bytes: Vec<u8>,
        stream: Option<&Stream>,
    ) -> Result<Handle, Error> {
        ctx.report(job, Flags::READ, &[])?;
        let version = match version {
            Some(expected)
                if ops::info(ctx, target)?.apis.contains(&guarded::hash()) =>
            {
                Some(expected)
            }
            _ => None,
        };
        let h = ctx.open(target, Rights::WRITE)?;
        let result = match (stream, version) {
            (Some(stream), Some(expected)) => guarded::Call(&mut ctx, h)
                .begin(guarded::Stage { expected, length: stream.len() }),
            (Some(stream), None) => {
                store::staging::Call(&mut ctx, h).begin(stream.len())
            }
            (None, Some(expected)) => guarded::Call(&mut ctx, h)
                .start(guarded::Replace { expected, bytes }),
            (None, None) => store::Call(&mut ctx, h).start(bytes),
        };
        let _ = ops::close(ctx, h);
        let rights = if stream.is_some() {
            Rights::READ.union(Rights::WRITE)
        } else {
            Rights::READ
        };
        ctx.open(result?, rights)
    }

    pub(super) fn saved(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        self.step_save(ctx, rd)?;
        let saves = self.saves.borrow();
        let save = saves.get(&rd).ok_or(Error::Gone)?;
        Ok(part(&encode(&save.status), at, len))
    }

    fn step_save(&self, ctx: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let (held, done) = self
            .saves
            .borrow()
            .get(&rd)
            .map(|save| (save.held, save.status.done))
            .ok_or(Error::Gone)?;
        if !done {
            let status = self
                .advance(ctx, rd, held.ok_or(Error::Gone)?)
                .unwrap_or_else(|error| store::Status {
                    directory: alloc::string::String::new(),
                    partial: alloc::string::String::new(),
                    done: error != Error::Busy,
                    error: alloc::format!("{error:?}"),
                });
            self.finish_if_done(ctx, rd, status)?;
        }
        Ok(())
    }

    fn advance(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        held: Handle,
    ) -> Result<store::Status, Error> {
        let status: store::Status =
            decode(&ops::read(ctx, held, 0, store::STATUS_BYTES)?)?;
        if status.done {
            return Ok(status);
        }
        let (buffer, stream) = self
            .saves
            .borrow()
            .get(&rd)
            .map(|save| (save.buffer, save.stream.clone()))
            .ok_or(Error::Gone)?;
        let Some(stream) = stream else { return Ok(status) };
        let mut stream = stream.try_borrow_mut().map_err(|_| Error::Busy)?;
        stream.pump(self, ctx, buffer, held)?;
        Ok(status)
    }

    /// The reader closed its handle or died. A save the store has whole
    /// goes on, and a stream that is not sealed is given up.
    pub(super) fn close_save(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mut saves = self.saves.borrow_mut();
        let Some(save) = saves.get_mut(&rd) else { return Ok(()) };
        save.unread = !save.status.done
            && save.stream.as_ref().is_none_or(|stream| {
                stream.try_borrow().is_ok_and(|stream| stream.sealed)
            });
        if save.unread {
            return Ok(());
        }
        let save = saves.remove(&rd);
        drop(saves);
        if let Some(mut save) = save {
            self.release_save(ctx, &mut save);
        }
        ctx.unregister(rd)
    }

    pub(super) fn release_save(&self, ctx: &dyn Calls, save: &mut Save) {
        if let Some(held) = save.held.take() {
            let _ = ops::close(ctx, held);
        }
        save.stream = None;
        self.state.borrow_mut().held -= core::mem::take(&mut save.charge);
    }

    fn finish_if_done(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        status: store::Status,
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
        status: store::Status,
    ) -> Result<(), Error> {
        let mut save =
            self.saves.borrow_mut().remove(&rd).ok_or(Error::Gone)?;
        let mut error = status.error;
        save.status.directory = status.directory;
        save.status.partial = status.partial;
        if error.is_empty()
            && let Err(failure) = self.install_save(ctx, &save)
        {
            error = alloc::format!("{failure:?}");
            save.status.directory.clear();
            save.status.partial.clear();
        }
        self.release_save(ctx, &mut save);
        save.status.done = true;
        save.status.error = error;
        if save.unread {
            return ctx.unregister(rd);
        }
        self.saves.borrow_mut().insert(rd, save);
        ctx.changed(rd, Kind::Modify)
    }

    fn install_save(&self, ctx: &dyn Calls, save: &Save) -> Result<(), Error> {
        if save.finish == Finish::Copy {
            return Ok(());
        }
        let version =
            crate::write_guard::written(ctx, save.held.ok_or(Error::Gone)?)?;
        if save.finish == Finish::Partial {
            self.remember(save.buffer, save.target, version);
            return Ok(());
        }
        if save.finish == Finish::Adopt {
            self.adopt(ctx, save.buffer, save.target)?;
        }
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { history, .. }) =
            state.nodes.get_mut(&save.buffer)
        else {
            return Err(Error::Gone);
        };
        history.publish(save.status.revision)?;
        drop(state);
        self.remember(save.buffer, save.target, version);
        ctx.changed(save.buffer, Kind::Modify)
    }
}
