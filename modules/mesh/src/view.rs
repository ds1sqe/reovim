//! One source lease, latest capture and at most one admitted parse.
use alloc::{format, string::String, vec::Vec};
use reovim_client_api::{draft, job, jobs};
use reovim_kernel_interface::{Calls, Error, Handle, Kind, Rd, Rights};
use reovim_mesh_api::{mesh, mesh_open};
use reovim_sdk::{Typed as _, cell, decode, encode, ops, walk::ROOT};

struct Active {
    h: Handle,
    epoch: u64,
    generation: u64,
}

pub struct View {
    pub source: Rd,
    pub snapshot: mesh::Snapshot,
    pub dirty: bool,
    held: Option<Handle>,
    cursor: u64,
    epoch: u64,
    capture: Option<mesh_open::Capture>,
    ready: Option<mesh_open::Capture>,
    active: Option<Active>,
    poll: bool,
}

impl View {
    pub fn new(source: Rd) -> Self {
        let capture =
            mesh_open::Capture { source, generation: 0, bytes: Vec::new() };
        let mut snapshot = crate::parse::snapshot(&capture);
        snapshot.pending = true;
        Self {
            source,
            snapshot,
            dirty: true,
            held: None,
            cursor: 0,
            epoch: 0,
            capture: None,
            ready: None,
            active: None,
            poll: false,
        }
    }

    pub fn acquire(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let held = ops::watch(ctx, self.source)?;
        self.held = Some(held);
        self.cursor = ops::since(ctx, 0)?.1;
        self.observe(generation(ctx, held)?, true)
    }

    pub fn advance(&mut self, ctx: &dyn Calls) -> Result<(), Error> {
        let held = self.held.ok_or(Error::Gone)?;
        let (events, cursor) = ops::since(ctx, self.cursor)?;
        self.cursor = cursor;
        let force = events.iter().any(|event| event.kind == Kind::Overflow);
        self.observe(generation(ctx, held)?, force)?;
        if self.active.is_some() && (self.poll || self.capture.is_none()) {
            self.poll = false;
            return self.collect(ctx);
        }
        self.poll = true;
        if self.capture.is_some() {
            return self.capture(ctx, held);
        }
        if self.active.is_none() && self.ready.is_some() {
            return self.start(ctx);
        }
        Ok(())
    }

    fn observe(&mut self, generation: u64, force: bool) -> Result<(), Error> {
        if !force && generation == self.snapshot.observed {
            return Ok(());
        }
        self.epoch = self.epoch.checked_add(1).ok_or(Error::NoSpace)?;
        self.snapshot.observed = generation;
        self.snapshot.pending = true;
        self.snapshot.valid = false;
        self.snapshot.line = 0;
        self.snapshot.error.clear();
        self.ready = None;
        self.capture = Some(mesh_open::Capture {
            source: self.source,
            generation,
            bytes: Vec::new(),
        });
        self.dirty = true;
        Ok(())
    }

    fn capture(&mut self, ctx: &dyn Calls, h: Handle) -> Result<(), Error> {
        let capture = self.capture.as_mut().ok_or(Error::Invalid)?;
        let at = capture.bytes.len();
        let len = u32::try_from(((1 << 20) + 1 - at).min(65_536))
            .map_err(|_| Error::Invalid)?;
        let bytes = ops::read(ctx, h, at as u64, len)?;
        let current = generation(ctx, h)?;
        if current != capture.generation {
            return self.observe(current, true);
        }
        if bytes.len() > (1 << 20) - at {
            self.fail("NoSpace: input exceeds 1 MiB".into());
            return Ok(());
        }
        let done = bytes.is_empty();
        capture.bytes.extend(bytes);
        if done {
            self.ready = self.capture.take();
        }
        Ok(())
    }

    fn start(&mut self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let capture = self.ready.take().ok_or(Error::Invalid)?;
        let home = cell::resolve(ctx, ROOT, "/self/dev/jobs")?;
        let h = ctx.open(home, Rights::WRITE)?;
        let result = jobs::Call(&mut ctx, h).start(jobs::Request {
            producer: "mesh.parse".into(),
            input: encode(&capture),
        });
        ops::close(ctx, h)?;
        let h = ctx.open(result?, Rights::READ)?;
        self.active = Some(Active {
            h,
            epoch: self.epoch,
            generation: capture.generation,
        });
        Ok(())
    }

    fn collect(&mut self, mut ctx: &dyn Calls) -> Result<(), Error> {
        let active = self.active.take().ok_or(Error::Invalid)?;
        let status = job::Call(&mut ctx, active.h).poll();
        let status = match status {
            Ok(status) if !status.done => {
                self.active = Some(active);
                return Ok(());
            }
            result => result,
        };
        ops::close(ctx, active.h)?;
        if active.epoch != self.epoch {
            return Ok(());
        }
        let status = status?;
        if !status.error.is_empty() {
            self.fail(status.error);
            return Ok(());
        }
        let current = generation(ctx, self.held.ok_or(Error::Gone)?)?;
        if current != active.generation {
            return self.observe(current, true);
        }
        let snapshot = checked(&status.output, self.source, current)?;
        self.install(snapshot);
        Ok(())
    }

    fn install(&mut self, mut snapshot: mesh::Snapshot) {
        if snapshot.valid {
            self.snapshot = snapshot;
        } else {
            self.snapshot.pending = false;
            self.snapshot.valid = false;
            self.snapshot.line = snapshot.line;
            self.snapshot.error = core::mem::take(&mut snapshot.error);
        }
        self.dirty = true;
    }

    pub fn fail(&mut self, error: String) {
        self.snapshot.pending = false;
        self.snapshot.valid = false;
        self.snapshot.line = 0;
        self.snapshot.error = error;
        self.capture = None;
        self.ready = None;
        self.dirty = true;
    }

    pub fn refused(&mut self, error: Error) {
        self.fail(format!("{error:?}"));
    }

    pub fn close(&mut self, ctx: &dyn Calls) {
        if let Some(active) = self.active.take() {
            let _ = ops::close(ctx, active.h);
        }
        if let Some(h) = self.held.take() {
            let _ = ops::close(ctx, h);
        }
    }
}

fn generation(mut ctx: &dyn Calls, h: Handle) -> Result<u64, Error> {
    let generation = draft::Call(&mut ctx, h).generation()?;
    if generation == 0 {
        return Err(Error::Invalid);
    }
    Ok(generation)
}

fn checked(
    bytes: &[u8],
    source: Rd,
    current: u64,
) -> Result<mesh::Snapshot, Error> {
    if bytes.len() > 65_536
        || !reovim_kernel_interface::value::fits(bytes, &mesh::Snapshot::ty())
    {
        return Err(Error::Invalid);
    }
    let snapshot: mesh::Snapshot = decode(bytes)?;
    if snapshot.source != source
        || snapshot.observed != current
        || snapshot.pending
    {
        return Err(Error::Stale);
    }
    validate(&snapshot)?;
    Ok(snapshot)
}

fn validate(snapshot: &mesh::Snapshot) -> Result<(), Error> {
    if !snapshot.valid {
        return invalid(snapshot);
    }
    let coordinates = snapshot.vertices.iter().flat_map(|v| [v.x, v.y, v.z]);
    let good = coordinates.into_iter().all(|n| n.is_finite() && n.abs() <= 1e6);
    let faces = snapshot.faces.iter().flat_map(|f| [f.a, f.b, f.c]);
    if !good
        || faces.into_iter().any(|i| i as usize >= snapshot.vertices.len())
        || snapshot.accepted != snapshot.observed
        || !snapshot.error.is_empty()
        || snapshot.line != 0
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

const fn invalid(snapshot: &mesh::Snapshot) -> Result<(), Error> {
    if snapshot.accepted != 0
        || snapshot.error.is_empty()
        || !snapshot.vertices.is_empty()
        || !snapshot.faces.is_empty()
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
