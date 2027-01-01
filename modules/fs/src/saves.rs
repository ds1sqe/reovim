//! A job read is the filesystem's explicit completion pump.

use super::{
    Calls, DriverId, Error, Flags, Fs, Kind, Rd, String, Vec, format, host,
    map, store,
};
use reovim_fs_api::{
    NO_TEMPORARY, PART_WRITTEN, WRITE_FAILED, entry::Identity, installed,
};
use reovim_kernel_interface::part;
use reovim_sdk::{encode, ops};

const MAX_SAVES: usize = 64;

const fn write_error(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::NotFound => Error::Gone,
        other => map(other),
    }
}

/// A start that the host refuses for good is a save that has ended: its
/// status has the cause by name, as after a write that failed later.
pub fn started(
    result: Result<Writer, reovim_host::Error>,
    status: store::Status,
) -> Result<(Writer, store::Status), Error> {
    match result {
        Ok(writer) => Ok((writer, status)),
        Err(error @ reovim_host::Error::Io) => {
            let error = cause(error.into());
            Ok((
                Writer::Refused,
                store::Status { done: true, error, ..pending() },
            ))
        }
        Err(error) => Err(write_error(error)),
    }
}

pub fn cause(error: host::StageError) -> String {
    use host::StageError::{
        Changed, Group, Host, Mode, ModeChanged, NoTemporary, OtherNames,
        Owner, PartWritten,
    };
    use reovim_fs_api::{KEEP_GROUP, KEEP_MODE, KEEP_OWNER, MODE_CHANGED};
    match error {
        Host(reovim_host::Error::IsDirectory) => store::IS_DIRECTORY.into(),
        Host(reovim_host::Error::Io) => WRITE_FAILED.into(),
        Host(error) => format!("{:?}", write_error(error)),
        NoTemporary(dir) => format!("{NO_TEMPORARY}{dir}"),
        PartWritten(path) => format!("{PART_WRITTEN}{path}"),
        ModeChanged(path) => {
            format!("{MODE_CHANGED}{}", path.unwrap_or_default())
        }
        OtherNames(path) => format!("{}{path}", reovim_fs_api::OTHER_NAMES),
        Owner => KEEP_OWNER.into(),
        Group => KEEP_GROUP.into(),
        Mode => KEEP_MODE.into(),
        Changed => store::CHANGED.into(),
    }
}

pub struct Save {
    source: Rd,
    creating: bool,
    pub(super) issuer: Option<u64>,
    path: String,
    writer: Writer,
    installed: Option<(u64, (u64, u64))>,
    status: store::Status,
}

impl installed::Api for Fs {
    fn identity(&self, _: &dyn Calls, rd: Rd) -> Result<Identity, Error> {
        let saves = self.saves.borrow();
        let save = saves.get(&rd).ok_or(Error::Gone)?;
        let (_, (device, number)) = save.installed.ok_or(Error::Busy)?;
        Ok(Identity { device, number })
    }
}

pub enum Writer {
    Refused,
    Whole(host::Replacement),
    Stream { writer: host::Staged, at: u64, length: u64, sealed: bool },
}

impl Writer {
    fn partial(&self) -> Option<&str> {
        match self {
            Self::Refused => None,
            Self::Whole(writer) => writer.partial(),
            Self::Stream { writer, .. } => writer.partial(),
        }
    }

    fn poll(&mut self) -> Option<Result<reovim_host::Stat, host::StageError>> {
        match self {
            Self::Refused => None,
            Self::Whole(writer) => writer.poll_written(),
            Self::Stream { writer, .. } => writer.poll_written(),
        }
    }
}

impl store::Api for Fs {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        self.replace(ctx, rd, None, bytes)
    }
}

impl store::guarded::Api for super::sources::Issuing<'_> {
    fn start(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: store::guarded::Replace,
    ) -> Result<Rd, Error> {
        self.fs.replace(ctx, rd, Some(request.expected), request.bytes)
    }

    fn begin(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        request: store::guarded::Stage,
    ) -> Result<Rd, Error> {
        let path = self.fs.checked(ctx, rd, true)?;
        let stage = Stage::Guarded(request.expected, self.cookie);
        self.fs.stage(ctx, rd, path, request.length, stage)
    }
}

impl Fs {
    fn replace(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: Option<u64>,
        bytes: Vec<u8>,
    ) -> Result<Rd, Error> {
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::Busy);
        }
        let path = self.checked(ctx, rd, true)?;
        self.idle(ctx, &path)?;
        let job = ctx.register(DriverId(0), ops::parent(ctx, rd)?, None)?;
        let started = self.begin(ctx, job, (rd, expected), path, bytes);
        if started.is_err() {
            let _ = ctx.unregister(job);
        }
        started.map(|()| job)
    }

    fn begin(
        &self,
        ctx: &dyn Calls,
        job: Rd,
        (source, expected): (Rd, Option<u64>),
        path: String,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        ctx.report(
            job,
            Flags::READ,
            &[store::version::decl(), installed::decl()],
        )?;
        let (status, over) = self.admitted(ctx, source, expected)?;
        let (writer, status) = if status.done {
            (Writer::Refused, status)
        } else {
            let writer =
                host::start_replace(&path, bytes, over, self.wake.clone());
            started(writer.map(Writer::Whole), status)?
        };
        self.saves.borrow_mut().insert(
            job,
            Save {
                source,
                creating: false,
                issuer: None,
                path,
                writer,
                status,
                installed: None,
            },
        );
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
        if let Some(Ok(stat)) = result
            && !save.creating
        {
            let (_, version) =
                self.record(save.source, super::Observation::Present(stat))?;
            save.installed = Some((version, stat.identity));
        }
        let installed = matches!(result, Some(Ok(_)));
        let done = result.is_some();
        if installed && let Some(name) = save.writer.partial() {
            save.status.partial = name.into();
        }
        if matches!(result, Some(Err(_))) {
            save.status.directory.clear();
        }
        if let Some(result) = result {
            save.status.done = true;
            save.status.error = result.err().map_or_else(String::new, cause);
        }
        let source = save.source;
        let bytes = part(&encode(&save.status), at, len);
        drop(saves);
        if installed {
            ctx.changed(source, Kind::Modify)?;
        }
        if done {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Atomic,
    /// Over this version alone, for the handle that asked.
    Guarded(u64, u64),
    New(u64),
    Copy(u64),
}

impl Stage {
    fn start(
        self,
        path: &str,
        length: u64,
        over: host::Expected,
        wake: Option<reovim_host::wake::Sender>,
    ) -> Result<Writer, reovim_host::Error> {
        let writer = match self {
            Self::Copy(_) => host::start_copy(path, length, wake),
            Self::New(_) => host::start_new(path, length, wake),
            Self::Atomic | Self::Guarded(..) => {
                host::start_staged(path, length, over, wake)
            }
        }?;
        Ok(Writer::Stream { writer, at: 0, length, sealed: false })
    }
}

pub const fn pending() -> store::Status {
    store::Status {
        done: false,
        error: String::new(),
        directory: String::new(),
        partial: String::new(),
    }
}

fn refused(error: &str, directory: &str) -> store::Status {
    store::Status {
        done: true,
        error: error.into(),
        directory: directory.into(),
        partial: String::new(),
    }
}

impl Fs {
    /// What a save may write over, or a finished status that refuses it.
    /// The caller has just observed `source`.
    fn admitted(
        &self,
        ctx: &dyn Calls,
        source: Rd,
        expected: Option<u64>,
    ) -> Result<(store::Status, host::Expected), Error> {
        let nodes = self.nodes.borrow();
        let node = nodes.get(&source).ok_or(Error::Gone)?;
        let (seen, version) = (node.seen, node.version);
        drop(nodes);
        let file = match seen {
            Some(super::Observation::Present(file))
                if file.kind == reovim_host::Kind::File =>
            {
                Some(file)
            }
            Some(super::Observation::Special) => {
                let special = refused(store::NOT_FILE, "");
                return Ok((special, host::Expected::Any));
            }
            // A directory refuses the save by itself.
            _ => None,
        };
        let over = match (expected, file) {
            (None, _) => host::Expected::Any,
            (Some(_), None) => host::Expected::Missing,
            (Some(at), Some(file)) if at == version => {
                host::Expected::Same(file)
            }
            _ => {
                let changed = refused(store::CHANGED, "");
                return Ok((changed, host::Expected::Any));
            }
        };
        Ok((prepare_parent(self, ctx, source)?, over))
    }
}

// A registered source can outlive its ancestors on disk. The check
// immediately before admission already observed the source itself.
fn prepare_parent(
    fs: &Fs,
    ctx: &dyn Calls,
    source: Rd,
) -> Result<store::Status, Error> {
    let mut status = pending();
    let seen = fs.nodes.borrow().get(&source).ok_or(Error::Gone)?.seen;
    if seen != Some(super::Observation::Missing) {
        return Ok(status);
    }
    let mut dir = ops::parent(ctx, source)?;
    let mut missing = Vec::new();
    while fs.absent_directory(dir)? {
        missing.push(dir);
        dir = ops::parent(ctx, dir)?;
    }
    for rd in missing.into_iter().rev() {
        let (path, _) = fs.path(rd)?;
        let directory = path
            .strip_prefix(fs.root.trim_end_matches('/'))
            .ok_or(Error::Invalid)?;
        if let Err(error) = host::mkdir(&path) {
            return Ok(refused_directory(directory, map(error)));
        }
        if status.directory.is_empty() {
            status.directory = directory.into();
        }
        fs.refresh_kind(ctx, rd, &path, true)?;
    }
    Ok(status)
}

impl Fs {
    fn absent_directory(&self, dir: Rd) -> Result<bool, Error> {
        let (path, _) = self.path(dir)?;
        if path == self.root {
            return Ok(false);
        }
        match host::stat(&path) {
            Ok(_) => Ok(false),
            Err(reovim_host::Error::NotFound) => Ok(true),
            Err(error) => Err(map(error)),
        }
    }
}

fn refused_directory(directory: &str, error: Error) -> store::Status {
    let cause = match error {
        Error::Denied => reovim_fs_api::MKDIR_DENIED,
        Error::Stale => reovim_fs_api::MKDIR_TAKEN,
        _ => reovim_fs_api::MKDIR_FAILED,
    };
    refused(cause, directory)
}

impl reovim_fs_api::copy::Api for super::sources::Issuing<'_> {
    fn begin(&self, ctx: &dyn Calls, rd: Rd, length: u64) -> Result<Rd, Error> {
        let path = self.fs.check(ctx, rd)?;
        self.fs.stage(ctx, rd, path, length, Stage::Copy(self.cookie))
    }
}

impl reovim_fs_api::creation::Api for super::sources::Issuing<'_> {
    fn begin_new(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        file: reovim_fs_api::creation::File,
    ) -> Result<Rd, Error> {
        let reovim_fs_api::creation::File { name, length } = file;
        let (dir, directory) = self.fs.path(rd)?;
        if !directory || !super::valid(&name) {
            return Err(Error::Invalid);
        }
        self.fs.stage(
            ctx,
            rd,
            super::join(&dir, &name),
            length,
            Stage::New(self.cookie),
        )
    }
}

impl store::staging::Api for Fs {
    fn begin(&self, ctx: &dyn Calls, rd: Rd, length: u64) -> Result<Rd, Error> {
        self.stage(ctx, rd, self.checked(ctx, rd, true)?, length, Stage::Atomic)
    }
}

impl Fs {
    // A LINK issuer owns the job until open, even on a lost reply.
    pub(super) fn unclaimed(&self, cookie: u64) -> Vec<Rd> {
        let mut saves = self.saves.borrow_mut();
        let unused: Vec<_> = saves
            .iter()
            .filter(|(_, save)| save.issuer == Some(cookie))
            .map(|(rd, _)| *rd)
            .collect();
        for rd in &unused {
            saves.remove(rd);
        }
        unused
    }

    fn stage(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: String,
        length: u64,
        stage: Stage,
    ) -> Result<Rd, Error> {
        if self.saves.borrow().len() >= MAX_SAVES {
            return Err(Error::Busy);
        }
        self.idle(ctx, &path)?;
        let parent = if matches!(stage, Stage::New(_)) {
            rd
        } else {
            ops::parent(ctx, rd)?
        };
        let job = ctx.register(DriverId(0), parent, None)?;
        let result = self.begin_staged(ctx, job, rd, path, length, stage);
        if result.is_err() {
            let _ = ctx.unregister(job);
        }
        result.map(|()| job)
    }
}

impl Fs {
    fn begin_staged(
        &self,
        ctx: &dyn Calls,
        job: Rd,
        source: Rd,
        path: String,
        length: u64,
        stage: Stage,
    ) -> Result<(), Error> {
        let flags = Flags::READ.union(Flags::WRITE);
        let creating = matches!(stage, Stage::New(_));
        let issuer = match stage {
            Stage::New(cookie)
            | Stage::Copy(cookie)
            | Stage::Guarded(_, cookie) => Some(cookie),
            Stage::Atomic => None,
        };
        if creating {
            ctx.report(job, flags, &[store::staged::decl()])?;
        } else {
            ctx.report(
                job,
                flags,
                &[
                    store::staged::decl(),
                    store::version::decl(),
                    installed::decl(),
                ],
            )?;
        }
        let (status, over) = match stage {
            Stage::Atomic => self.admitted(ctx, source, None)?,
            Stage::Guarded(expected, _) => {
                self.admitted(ctx, source, Some(expected))?
            }
            _ => (pending(), host::Expected::Any),
        };
        let (writer, status) = if status.done {
            (Writer::Refused, status)
        } else {
            let writer = stage.start(&path, length, over, self.wake.clone());
            started(writer, status)?
        };
        self.saves.borrow_mut().insert(
            job,
            Save {
                source,
                creating,
                issuer,
                path,
                writer,
                status,
                installed: None,
            },
        );
        Ok(())
    }

    pub(super) fn staged_write(
        &self,
        rd: Rd,
        offset: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        let mut saves = self.saves.borrow_mut();
        let save = saves.get_mut(&rd).ok_or(Error::Gone)?;
        let Writer::Stream { writer, at, length, sealed } = &mut save.writer
        else {
            return Err(Error::Unsupported);
        };
        let end =
            offset.checked_add(bytes.len() as u64).ok_or(Error::Invalid)?;
        if *sealed || save.status.done || offset != *at || end > *length {
            return Err(Error::Invalid);
        }
        if bytes.len() > 65_536 {
            return Err(Error::NoSpace);
        }
        // A writer that has ended takes no more. Its status says why.
        if !writer.write(offset, bytes).unwrap_or(false) {
            return Err(Error::Busy);
        }
        *at = end;
        Ok(bytes.len())
    }
}

impl store::staged::Api for Fs {
    fn seal(&self, _: &dyn Calls, rd: Rd) -> Result<(), Error> {
        let mut saves = self.saves.borrow_mut();
        let save = saves.get_mut(&rd).ok_or(Error::Gone)?;
        let Writer::Stream { writer, at, length, sealed } = &mut save.writer
        else {
            return Err(Error::Unsupported);
        };
        if *at != *length {
            return Err(Error::Invalid);
        }
        if !writer.seal().unwrap_or(false) {
            return Err(Error::Busy);
        }
        *sealed = true;
        Ok(())
    }
}

impl store::version::Api for Fs {
    fn capture(&self, ctx: &dyn Calls, rd: Rd) -> Result<u64, Error> {
        if let Some(save) = self.saves.borrow().get(&rd) {
            return save
                .installed
                .map(|(version, _)| version)
                .ok_or(Error::Busy);
        }
        let (path, _) = self.path(rd)?;
        self.observe(ctx, rd, &path).map(|(_, version)| version)
    }

    fn changed(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<bool, Error> {
        if let Some(save) = self.saves.borrow().get(&rd) {
            return Ok(save.installed.ok_or(Error::Busy)?.0 != expected);
        }
        store::admission::Api::check(self, ctx, rd, expected)
            .map(|state| state.changed)
    }
}

impl store::admission::Api for Fs {
    fn check(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        expected: u64,
    ) -> Result<store::admission::State, Error> {
        let (path, _) = self.path(rd)?;
        let (now, version) = self.observe(ctx, rd, &path)?;
        let file = match now {
            super::Observation::Present(s)
                if s.kind == reovim_host::Kind::File =>
            {
                Some(s)
            }
            _ => None,
        };
        Ok(store::admission::State {
            changed: file.is_some() && version != expected,
            read_only: file.is_some_and(|s| s.read_only),
        })
    }
}
