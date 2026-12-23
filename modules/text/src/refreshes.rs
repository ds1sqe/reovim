//! Reader-driven source capture installs one guarded, published History child.

use alloc::{string::String, vec::Vec};
use reovim_kernel_interface::{
    Calls, DriverId, Error, Flags, Handle, Kind, Rd, Rights, part,
};
use reovim_sdk::{encode, ops, source};

use crate::{
    Node, Text, refresh, resident, resident::EAGER_BYTES, states::History,
    write_guard::Stamp,
};
use reovim_text_api::recovery;

struct Input {
    held: Handle,
    length: usize,
}

pub struct Refresh {
    pub buffer: Rd,
    source: Rd,
    expected: u64,
    published: u64,
    force: bool,
    stamp: Stamp,
    readers: usize,
    input: Option<Input>,
    bytes: Vec<u8>,
    charge: usize,
    status: refresh::Status,
}

impl refresh::Api for Text {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<Rd, Error> {
        self.begin_refresh(ctx, rd, expected, None)
    }
}

impl recovery::Api for Text {
    fn changed(&self, ctx: &dyn Calls, rd: Rd) -> Result<bool, Error> {
        let Some(state) = self.admission(ctx, rd)? else {
            return Ok(false);
        };
        // Write admission allows recreation. Checking a file also needs
        // to notice removal and loss of read access without a version bump.
        if !state.changed {
            let source = self.state.borrow().versions[&rd].0;
            let h = ctx.open(source, Rights::READ)?;
            let read = ops::read(ctx, h, 0, 0);
            let closed = ops::close(ctx, h);
            read?;
            closed?;
        }
        Ok(state.changed)
    }

    fn restore(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: recovery::Restore,
    ) -> Result<(), Error> {
        self.saving_idle(ctx, rd)?;
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { source, history }) = state.nodes.get_mut(&rd)
        else {
            return Err(Error::Unsupported);
        };
        let guard = request.guard;
        if *source != Some(guard.source)
            || history.head() != guard.head
            || history.published_revision() != guard.published
        {
            return Err(Error::Stale);
        }
        if history.head() == request.target {
            return Ok(());
        }
        if !history.abandon(request.target)? {
            return Err(Error::Invalid);
        }
        drop(state);
        ctx.changed(rd, Kind::Modify)
    }

    fn reload(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        guard: recovery::Guard,
    ) -> Result<Rd, Error> {
        self.begin_refresh(ctx, rd, guard.head, Some(&guard))
    }
}

impl Text {
    fn begin_refresh(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
        guard: Option<&recovery::Guard>,
    ) -> Result<Rd, Error> {
        if expected == 0 {
            return Err(Error::Invalid);
        }
        if self.refreshes.borrow().len() == 64 {
            return Err(Error::NoSpace);
        }
        self.saving_idle(ctx, rd)?;
        let (source, published) =
            self.refresh_guard(rd, expected, guard.is_some())?;
        if let Some(guard) = guard
            && (source != guard.source || published != guard.published)
        {
            return Err(Error::Stale);
        }
        let job = ctx.register(DriverId(0), rd, None)?;
        if let Err(error) = ctx.report(job, Flags::READ, &[]) {
            let _ = ctx.unregister(job);
            return Err(error);
        }
        self.refreshes.borrow_mut().insert(
            job,
            Refresh {
                buffer: rd,
                source,
                expected,
                published,
                force: guard.is_some(),
                stamp: Stamp::default(),
                readers: 0,
                input: None,
                bytes: Vec::new(),
                charge: 0,
                status: refresh::Status {
                    done: false,
                    error: String::new(),
                    revision: expected,
                    changed: false,
                },
            },
        );
        Ok(job)
    }
}

impl Text {
    pub(super) fn refreshing(&self, buffer: Rd) -> bool {
        self.refreshes
            .borrow()
            .values()
            .any(|job| job.buffer == buffer && !job.status.done)
    }

    fn refresh_guard(
        &self,
        rd: Rd,
        expected: u64,
        force: bool,
    ) -> Result<(Rd, u64), Error> {
        let state = self.state.borrow();
        let Some(Node::Buffer { source, history }) = state.nodes.get(&rd)
        else {
            return Err(Error::Unsupported);
        };
        if history.head() != expected {
            return Err(Error::Stale);
        }
        // Only an asked-for reload may end the undo of a large source.
        if !force || history.pieces().is_none() {
            history.published_bytes()?;
        }
        Ok((source.ok_or(Error::Invalid)?, history.published_revision()))
    }

    pub(super) fn refresh_opened(&self, rd: Rd) {
        if let Some(job) = self.refreshes.borrow_mut().get_mut(&rd) {
            job.readers += 1;
        }
    }

    pub(super) fn close_refresh(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
    ) -> Result<(), Error> {
        let mut job =
            self.refreshes.borrow_mut().remove(&rd).ok_or(Error::Gone)?;
        job.readers -= 1;
        if job.readers > 0 {
            self.refreshes.borrow_mut().insert(rd, job);
            return Ok(());
        }
        self.release_refresh(ctx, &mut job);
        ctx.unregister(rd)
    }

    fn release_refresh(&self, ctx: &dyn Calls, job: &mut Refresh) {
        if let Some(input) = job.input.take() {
            let _ = ops::close(ctx, input.held);
        }
        self.state.borrow_mut().held -= core::mem::take(&mut job.charge);
        job.bytes = Vec::new();
    }

    pub(super) fn refreshed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        len: usize,
    ) -> Result<Vec<u8>, Error> {
        let mut job =
            self.refreshes.borrow_mut().remove(&rd).ok_or(Error::Gone)?;
        let notify = self.advance_refresh(ctx, &mut job);
        let answer = part(&encode(&job.status), at, len);
        self.refreshes.borrow_mut().insert(rd, job);
        if notify {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(answer)
    }

    fn advance_refresh(&self, ctx: &dyn Calls, job: &mut Refresh) -> bool {
        if job.status.done {
            return false;
        }
        let step = self.refresh_step(ctx, job);
        if step == Err(Error::Busy) {
            return false;
        }
        match step {
            Ok(false) => return false,
            Ok(true) => {}
            Err(error) => job.status.error = alloc::format!("{error:?}"),
        }
        job.status.done = true;
        self.release_refresh(ctx, job);
        true
    }

    fn refresh_step(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<bool, Error> {
        let Some(input) = &job.input else {
            self.refresh_source(ctx, job)?;
            return Ok(false);
        };
        if self.resident.borrow().contains_key(&job.buffer) {
            self.reopen_source(ctx, job)?;
            return Ok(true);
        }
        if job.bytes.len() < input.length {
            self.refresh_chunk(ctx, job)?;
            return Ok(false);
        }
        ops::read(ctx, input.held, 0, 0)?;
        self.install_refresh(ctx, job)?;
        self.remember(job.buffer, job.source, core::mem::take(&mut job.stamp));
        Ok(true)
    }

    fn refresh_source(
        &self,
        mut ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<(), Error> {
        job.stamp = crate::write_guard::capture(ctx, job.source)?;
        let h = ctx.open(job.source, Rights::READ)?;
        let leased = source::Call(&mut ctx, h).lease();
        let _ = ops::close(ctx, h);
        let lease = leased?;
        let length =
            usize::try_from(lease.length).map_err(|_| Error::NoSpace)?;
        let input = Input { held: ctx.open(lease.over, Rights::READ)?, length };
        job.input = Some(input);
        if crate::write_guard::capture(ctx, job.source)? != job.stamp {
            return Err(Error::Stale);
        }
        if self.resident.borrow().contains_key(&job.buffer) {
            return Ok(());
        }
        self.reserve_refresh(ctx, job, lease.length)?;
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&job.buffer)
        else {
            return Err(Error::Gone);
        };
        job.status.changed =
            history.published_bytes()?.len() as u64 != lease.length;
        Ok(())
    }

    fn reserve_refresh(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
        length: u64,
    ) -> Result<(), Error> {
        // What is too large to open as a text is so to read again.
        if length > EAGER_BYTES {
            return Err(Error::NoSpace);
        }
        let length = usize::try_from(length).map_err(|_| Error::NoSpace)?;
        job.bytes.try_reserve_exact(length).map_err(|_| Error::NoSpace)?;
        // Closed texts and old states make way once the file is read
        // whole: until then the load can fail, and it takes only the
        // room that is left.
        self.loadable(ctx, length, job.bytes.capacity(), job.buffer)?;
        job.charge = job.bytes.capacity().min(self.left());
        self.state.borrow_mut().held += job.charge;
        Ok(())
    }

    fn refresh_chunk(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<(), Error> {
        let input = job.input.as_ref().ok_or(Error::Gone)?;
        let at = job.bytes.len();
        let count = (input.length - at).min(16384);
        let chunk = ops::read(
            ctx,
            input.held,
            at as u64,
            u32::try_from(count).map_err(|_| Error::Invalid)?,
        )?;
        if chunk.len() != count {
            return Err(Error::Stale);
        }
        let state = self.state.borrow();
        let Some(Node::Buffer { history, .. }) = state.nodes.get(&job.buffer)
        else {
            return Err(Error::Gone);
        };
        job.status.changed |= history.published_bytes()?.get(at..at + count)
            != Some(chunk.as_slice());
        job.bytes.extend(chunk);
        Ok(())
    }

    /// A large Buffer reads its source on demand. The new lease replaces
    /// the old one, and edits of the old bytes go with it.
    fn reopen_source(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<(), Error> {
        let (source, published) =
            self.refresh_guard(job.buffer, job.expected, job.force)?;
        if source != job.source || published != job.published {
            return Err(Error::Stale);
        }
        let input = job.input.as_ref().ok_or(Error::Gone)?;
        ops::read(ctx, input.held, 0, 0)?;
        let took = History::byte_cost(&Vec::new());
        let mut state = self.state.borrow_mut();
        let Some(Node::Buffer { history, .. }) =
            state.nodes.get_mut(&job.buffer)
        else {
            return Err(Error::Gone);
        };
        let freed = history.reopen(input.length as u64);
        job.status.revision = history.head();
        job.status.changed = true;
        state.held += took;
        state.held -= freed;
        drop(state);
        let next = resident::Input::new(input.held, input.length as u64);
        job.input = None;
        let old = self.resident.borrow_mut().insert(job.buffer, next);
        if let Some(old) = old {
            let _ = ops::close(ctx, old.held);
        }
        self.remember(job.buffer, job.source, core::mem::take(&mut job.stamp));
        ctx.changed(job.buffer, Kind::Modify)
    }

    fn install_refresh(
        &self,
        ctx: &dyn Calls,
        job: &mut Refresh,
    ) -> Result<(), Error> {
        let (source, published) =
            self.refresh_guard(job.buffer, job.expected, job.force)?;
        if source != job.source || published != job.published {
            return Err(Error::Stale);
        }
        job.status.changed |= job.force && published != job.expected;
        if !job.status.changed {
            return Ok(());
        }
        if !job.force && published != job.expected {
            return Err(Error::Stale);
        }
        let more = job.bytes.capacity() - job.charge;
        let closed = self.loadable(ctx, job.bytes.len(), more, job.buffer)?;
        closed.into_iter().try_for_each(|rd| self.let_go(ctx, rd))?;
        self.make_room(more, Some(job.buffer))?;
        let mut state = self.state.borrow_mut();
        state.held += more;
        job.charge += more;
        let Some(Node::Buffer { history, .. }) =
            state.nodes.get_mut(&job.buffer)
        else {
            return Err(Error::Gone);
        };
        // No save of this Buffer runs beside a refresh, and what a
        // handle was opened on is released by the publication just below.
        let bytes = core::mem::take(&mut job.bytes);
        let freed = history.commit("refresh", bytes, job.charge, &[])?;
        history.published();
        history.ours = false;
        job.status.revision = history.head();
        job.charge = 0; // The same allocation now belongs to History.
        state.held -= freed;
        drop(state);
        ctx.changed(job.buffer, Kind::Modify)
    }
}
