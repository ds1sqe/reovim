#![no_std]
#![forbid(unsafe_code)]
//! The fs Driver: one directory mirrored under `/module/fs/root`.
//! Directories are Containers whose children appear on `lookup`; files
//! are Read/Write byte rds. Once discovered, a file keeps its registered
//! path for the session. Disappearance and reappearance emit Modify when
//! observed. Reads of a missing file fail; a whole write recreates it.
//! A Buffer can retain the rd without holding an open handle. Fs speaks
//! to the machine through host/os only and learns of edits behind its
//! back by comparing file identity, length and modification time.

extern crate alloc;

mod ignore_glob;
#[cfg(test)]
mod ignore_tests;
mod ignoring;
mod members;
mod native;
mod scanning;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use reovim_fs_api::entry;
pub use reovim_fs_api::{fs, fs_native, scan};
use reovim_host::fs as host;
use reovim_kernel_interface::{
    Booted, Calls, Decl, Driver, DriverId, Error, Flags, Hash, Kind, Module,
    Rd, Reply, Rights,
};
use reovim_sdk::store;

mod saves;
mod sources;

/// A directory: Container, WRITE for `create` and `mkdir`.
const DIR: Flags = Flags::READ.union(Flags::WRITE).union(Flags::CONTAINER);
/// A file: bytes.
const FILE: Flags = Flags::READ.union(Flags::WRITE);

struct Node {
    path: String,
    dir: bool,
    seen: Option<Observation>,
    version: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Observation {
    Present(reovim_host::Stat),
    /// A pipe, a socket or a device, which has no text.
    Special,
    Missing,
}

impl Observation {
    fn directory(self) -> bool {
        matches!(self, Self::Present(stat)
            if stat.kind == reovim_host::Kind::Dir)
    }
}

/// The Driver and its Module in one; pass it twice at `load`.
pub struct Fs {
    root: String,
    decls: [Decl; 5],
    pages: RefCell<BTreeMap<u64, members::Remaining>>,
    nodes: RefCell<BTreeMap<Rd, Node>>,
    saves: RefCell<BTreeMap<Rd, saves::Save>>,
    by_path: RefCell<BTreeMap<String, Rd>>,
    listings: RefCell<scanning::Cache>,
    ignores: RefCell<ignoring::Cache>,
    sources: RefCell<sources::Sources>,
    /// Told when a save's writer takes a part or ends, so the loop
    /// that owns this mirror need not wait out a timer for the next.
    wake: Option<reovim_host::wake::Sender>,
}

/// `name` below `dir`, with one slash between even for a root of `/`.
fn join(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

/// One path segment the mirror accepts.
fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\0'])
        && name != "."
        && name != ".."
}

/// Whether a directory is at `path` now.
fn directory(path: &str) -> bool {
    host::stat(path).is_ok_and(|stat| stat.kind == reovim_host::Kind::Dir)
}

/// Host failures on a path that is not (yet) an rd. A name already
/// taken is `Stale`: the caller asked for one that was free.
const fn map(error: reovim_host::Error) -> Error {
    match error {
        reovim_host::Error::NotFound => Error::Invalid,
        reovim_host::Error::Exists => Error::Stale,
        reovim_host::Error::Denied => Error::Denied,
        reovim_host::Error::Busy => Error::Busy,
        // The Kernel has no word for a failed operation. Busy would ask
        // for another try, and callers take Unsupported for a directory
        // without entries and Invalid for a file that is not there.
        reovim_host::Error::Io => Error::Closed,
        reovim_host::Error::Unsupported | reovim_host::Error::IsDirectory => {
            Error::Unsupported
        }
    }
}

/// The fs Module over `root`, ready for `load`.
#[must_use]
pub fn boot(root: &str) -> Booted {
    bound(root).0
}

/// Assemble FS together with its owned directory identity resolver.
/// The resolver consults registered nodes only; it never probes the disk.
///
/// ```
/// let (module, directory) = reovim_module_fs::bound("/");
/// assert!(directory(reovim_kernel_interface::Rd(0)).is_err());
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn bound(root: &str) -> (Booted, reovim_fs_api::Directory) {
    bound_woken(root, None)
}

/// As [`bound`], with the sender its save writers wake the owner's
/// loop through.
///
/// ```
/// let (module, _) = reovim_module_fs::bound_woken("/", None);
/// assert!(!module.drivers.is_empty());
/// ```
#[must_use]
pub fn bound_woken(
    root: &str,
    wake: Option<reovim_host::wake::Sender>,
) -> (Booted, reovim_fs_api::Directory) {
    let mut fs = Fs::new(String::from(root));
    fs.wake = wake;
    let fs = Rc::new(fs);
    let owner = fs.clone();
    let directory = Rc::new(move |rd| {
        let (path, dir) = owner.path(rd)?;
        dir.then(|| path.into_bytes()).ok_or(Error::Unsupported)
    });
    (Booted { module: fs.clone(), drivers: alloc::vec![fs] }, directory)
}

impl Fs {
    /// Mirror the directory at `root`.
    #[must_use]
    pub fn new(root: String) -> Self {
        Self {
            root,
            decls: [
                fs::decl(),
                scan::decl(),
                reovim_fs_api::members::decl(),
                reovim_fs_api::creation::decl(),
                reovim_fs_api::above::decl(),
            ],
            pages: RefCell::default(),
            nodes: RefCell::new(BTreeMap::new()),
            saves: RefCell::default(),
            by_path: RefCell::new(BTreeMap::new()),
            listings: RefCell::new(scanning::Cache::default()),
            ignores: RefCell::new(ignoring::Cache::default()),
            sources: RefCell::default(),
            wake: None,
        }
    }

    fn path(&self, rd: Rd) -> Result<(String, bool), Error> {
        let nodes = self.nodes.borrow();
        let node = nodes.get(&rd).ok_or(Error::Invalid)?;
        Ok((node.path.clone(), node.dir))
    }

    fn known(&self, path: &str) -> Option<Rd> {
        self.by_path.borrow().get(path).copied()
    }

    /// Register `path` as `name` under `parent`, unless it already is.
    fn add(
        &self,
        ctx: &dyn Calls,
        parent: Rd,
        name: &str,
        path: String,
        dir: bool,
    ) -> Result<Rd, Error> {
        if let Some(rd) = self.known(&path) {
            return Ok(rd);
        }
        let rd = ctx.register(DriverId(0), parent, Some(name))?;
        self.report_kind(ctx, rd, &path, dir, false)?;
        self.by_path.borrow_mut().insert(path.clone(), rd);
        self.nodes
            .borrow_mut()
            .insert(rd, Node { path, dir, seen: None, version: 0 });
        Ok(rd)
    }

    /// A registered name can be of the other kind now. It keeps the apis
    /// of both, so a Buffer or a listing that is still over it goes on
    /// when the first kind comes back.
    fn refresh_kind(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: &str,
        dir: bool,
    ) -> Result<(), Error> {
        let previous = self.nodes.borrow().get(&rd).ok_or(Error::Gone)?.dir;
        if previous == dir {
            return Ok(());
        }
        self.report_kind(ctx, rd, path, dir, true)?;
        self.nodes.borrow_mut().get_mut(&rd).ok_or(Error::Gone)?.dir = dir;
        if dir {
            // The Kernel may have asked for the names of this row when it
            // was a file, and does not ask twice. A directory that cannot
            // be read is one all the same.
            let _ = self.list(ctx, rd, path);
        }
        Ok(())
    }

    fn report_kind(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: &str,
        dir: bool,
        both: bool,
    ) -> Result<(), Error> {
        let file_apis = [
            store::decl(),
            reovim_sdk::source::decl(),
            reovim_sdk::source2::decl(),
            store::staging::decl(),
            reovim_fs_api::copy::decl(),
            store::version::decl(),
            store::admission::decl(),
            store::guarded::decl(),
            store::appending::decl(),
        ];
        let (flags, own, other): (_, &[Decl], &[Decl]) = if dir {
            (DIR, &self.decls, &file_apis)
        } else {
            (FILE, &file_apis, &self.decls)
        };
        let mut apis = own.to_vec();
        if both {
            apis.extend_from_slice(other);
        }
        apis.push(entry::decl());
        if path == self.root {
            apis.push(fs_native::decl());
        }
        ctx.report(rd, flags, &apis)
    }

    /// One child by name, or every child for an empty name.
    fn child(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Result<Rd, Error> {
        let (path, dir) = self.path(rd)?;
        if !dir && !directory(&path) {
            return Err(Error::Unsupported);
        }
        self.refresh_kind(ctx, rd, &path, true)?;
        if name.is_empty() {
            return self.list(ctx, rd, &path);
        }
        if !valid(name) {
            return Err(Error::Invalid);
        }
        let path = join(&path, name);
        // A pipe, a socket or a device gets its row as a file does. It has
        // no text to read or write, and `inspect` says what it is.
        let dir = match host::metadata(&path) {
            Ok(stat) => {
                stat.is_some_and(|stat| stat.kind == reovim_host::Kind::Dir)
            }
            // Nothing is there, so there is nothing to hand back.
            Err(reovim_host::Error::NotFound) => return Err(Error::Gone),
            Err(other) => return Err(map(other)),
        };
        self.add(ctx, rd, name, path, dir)
    }

    fn list(&self, ctx: &dyn Calls, rd: Rd, path: &str) -> Result<Rd, Error> {
        let entries = host::list(path).map_err(map)?;
        for entry in entries.iter().filter(|e| valid(&e.name)) {
            let dir = entry.kind == reovim_host::Kind::Dir;
            let child = join(path, &entry.name);
            self.add(ctx, rd, &entry.name, child, dir)?;
        }
        Ok(rd)
    }

    /// `stat` the file behind `rd`; a moved `mtime` is a Modify, and
    /// a file that is no longer on disk is Gone.
    fn check(&self, ctx: &dyn Calls, rd: Rd) -> Result<String, Error> {
        self.checked(ctx, rd, false)
    }

    /// The path of a file to read or write. What the disk has decides,
    /// not the kind this row had. A whole-file replacement can create the
    /// file at this registered path.
    fn checked(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        replacing: bool,
    ) -> Result<String, Error> {
        let (path, _) = self.path(rd)?;
        let (now, _) = self.observe(ctx, rd, &path)?;
        let dir = now.directory();
        // A read of a file leaves a row that was a directory one: its
        // names are found again when the directory comes back.
        if dir || replacing {
            self.refresh_kind(ctx, rd, &path, dir)?;
        }
        match now {
            _ if replacing => Ok(path),
            Observation::Missing => Err(Error::Gone),
            Observation::Present(_) if dir => Err(Error::Unsupported),
            Observation::Present(_) => Ok(path),
            Observation::Special => Err(Error::Closed),
        }
    }

    fn observe(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: &str,
    ) -> Result<(Observation, u64), Error> {
        let now = match host::metadata(path) {
            Ok(Some(stat)) => Observation::Present(stat),
            Ok(None) => Observation::Special,
            Err(reovim_host::Error::NotFound) => Observation::Missing,
            Err(error) => return Err(map(error)),
        };
        let (seen, version) = self.record(rd, now)?;
        let missing = now == Observation::Missing;
        if missing && seen != Some(now) {
            self.listings.borrow_mut().clear();
            self.ignores.borrow_mut().clear();
        }
        if seen != Some(now) && (missing || seen.is_some()) {
            ctx.changed(rd, Kind::Modify)?;
        }
        Ok((now, version))
    }

    fn record(
        &self,
        rd: Rd,
        now: Observation,
    ) -> Result<(Option<Observation>, u64), Error> {
        let mut nodes = self.nodes.borrow_mut();
        let node = nodes.get_mut(&rd).ok_or(Error::Gone)?;
        let seen = node.seen;
        let same = match (seen, now) {
            (Some(Observation::Present(old)), Observation::Present(new)) => {
                old.same_content(&new)
            }
            _ => seen == Some(now),
        };
        if !same {
            node.version = node.version.checked_add(1).ok_or(Error::NoSpace)?;
        }
        node.seen = Some(now);
        Ok((seen, node.version))
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        at: u64,
        bytes: &[u8],
    ) -> Result<usize, Error> {
        if self.saves.borrow().contains_key(&rd) {
            return self.staged_write(rd, at, bytes);
        }
        let path = self.checked(ctx, rd, at == 0)?;
        self.idle(ctx, &path)?;
        // The whole file is replaced or left alone; a tail is written.
        let count = if at == 0 {
            host::replace(&path, bytes).map(|()| bytes.len())
        } else {
            host::write(&path, at, bytes)
        };
        let count = count.map_err(map)?;
        self.written(ctx, rd, &path)?;
        Ok(count)
    }

    fn written(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        path: &str,
    ) -> Result<(), Error> {
        self.record(rd, Observation::Present(host::stat(path).map_err(map)?))?;
        ctx.changed(rd, Kind::Modify)
    }

    /// A new file, or a new directory, under the directory `rd`.
    fn make(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        name: &str,
        dir: bool,
    ) -> Result<Rd, Error> {
        let (path, _) = self.path(rd)?;
        if !valid(name) {
            return Err(Error::Invalid);
        }
        let path = join(&path, name);
        if dir { host::mkdir(&path) } else { host::create(&path) }
            .map_err(map)?;
        if let Some(known) = self.known(&path) {
            self.refresh_kind(ctx, known, &path, dir)?;
            return Ok(known);
        }
        self.add(ctx, rd, name, path, dir)
    }
}

impl Module for Fs {
    fn start(&self, ctx: &dyn Calls, home: Rd) -> Result<(), Error> {
        self.sources.borrow_mut().home = Some(home);
        self.add(ctx, home, "root", self.root.clone(), true).map(|_| ())
    }
}

impl Driver for Fs {
    fn lookup(&self, ctx: &dyn Calls, rd: Rd, name: &str) -> Reply<Rd> {
        self.child(ctx, rd, name).into()
    }

    fn open(&self, _: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        let opened = self.sources.borrow_mut().open(rd, rights);
        if opened.is_ok()
            && let Some(save) = self.saves.borrow_mut().get_mut(&rd)
        {
            save.issuer = None;
        }
        opened.into()
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        let rd = match self.sources.borrow().rd(h) {
            Ok(rd) => rd,
            Err(error) => return Reply::err(error),
        };
        if let Some(result) = self.sources.borrow_mut().read(rd, at, len) {
            return result.into();
        }
        if self.saves.borrow().contains_key(&rd) {
            return self.saved(ctx, rd, at, len).into();
        }
        let bytes = self
            .check(ctx, rd)
            .and_then(|path| host::read(&path, at, len).map_err(map));
        bytes.into()
    }

    fn write(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        buf: &[u8],
    ) -> Reply<usize> {
        self.sources
            .borrow()
            .rd(h)
            .and_then(|rd| self.write(ctx, rd, at, buf))
            .into()
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.pages.borrow_mut().remove(&h);
        let mut closed = match self.sources.borrow_mut().close(h) {
            Ok(closed) => closed,
            Err(error) => return Reply::err(error),
        };
        let legacy = matches!(closed.retirement, sources::Retirement::Legacy);
        let saved =
            !legacy && self.saves.borrow_mut().remove(&closed.rd).is_some();
        let mut result = if legacy || saved {
            ctx.unregister(closed.rd)
        } else if matches!(closed.retirement, sources::Retirement::Served) {
            ctx.retire(closed.rd)
        } else {
            Ok(())
        };
        if closed.link {
            closed.unused.extend(self.unclaimed(h));
        }
        for over in closed.unused {
            let retired = ctx.unregister(over);
            result = result.and(retired);
        }
        result.into()
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        number: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        let rd = match self.sources.borrow().rd(h) {
            Ok(rd) => rd,
            Err(error) => return Reply::err(error),
        };
        if api == reovim_sdk::source::hash() {
            return reovim_sdk::source::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == reovim_sdk::source2::hash() {
            let issuer = sources::Issuing { fs: self, cookie: h };
            return reovim_sdk::source2::dispatch(
                &issuer, ctx, rd, number, input,
            )
            .into();
        }
        let issuer = sources::Issuing { fs: self, cookie: h };
        if api == reovim_fs_api::copy::hash() {
            return reovim_fs_api::copy::dispatch(
                &issuer, ctx, rd, number, input,
            )
            .into();
        }
        if api == reovim_fs_api::creation::hash() {
            return reovim_fs_api::creation::dispatch(
                &issuer, ctx, rd, number, input,
            )
            .into();
        }
        if api == store::staging::hash() {
            return store::staging::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == store::staged::hash() {
            return store::staged::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == store::admission::hash() {
            return store::admission::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == store::guarded::hash() {
            return store::guarded::dispatch(&issuer, ctx, rd, number, input)
                .into();
        }
        if api == store::appending::hash() {
            return store::appending::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == store::version::hash() {
            return store::version::dispatch(self, ctx, rd, number, input)
                .into();
        }
        if api == store::hash() {
            return store::dispatch(self, ctx, rd, number, input).into();
        }
        if api == reovim_fs_api::above::hash() {
            return reovim_fs_api::above::dispatch(
                self, ctx, rd, number, input,
            )
            .into();
        }
        if api == fs_native::hash() {
            return fs_native::dispatch(self, ctx, rd, number, input).into();
        }
        if api == reovim_fs_api::members::hash() {
            let reader = members::Reader { fs: self, cookie: h };
            return reovim_fs_api::members::dispatch(
                &reader, ctx, rd, number, input,
            )
            .into();
        }
        if api == scan::hash() {
            return scan::dispatch(self, ctx, rd, number, input).into();
        }
        if api == reovim_fs_api::installed::hash() {
            return reovim_fs_api::installed::dispatch(
                self, ctx, rd, number, input,
            )
            .into();
        }
        if api == entry::hash() {
            return entry::dispatch(self, ctx, rd, number, input).into();
        }
        fs::dispatch(self, ctx, rd, number, input).into()
    }
}

impl store::appending::Api for Fs {
    fn append(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        bytes: Vec<u8>,
    ) -> Result<u32, Error> {
        let path = self.checked(ctx, rd, false)?;
        self.idle(ctx, &path)?;
        let done = host::append(&path, &bytes).map_err(map)?;
        self.written(ctx, rd, &path)?;
        u32::try_from(done).map_err(|_| Error::Invalid)
    }
}

impl entry::Api for Fs {
    fn inspect(&self, ctx: &dyn Calls, rd: Rd) -> Result<entry::Entry, Error> {
        let (path, _) = self.path(rd)?;
        let stat = match host::metadata(&path) {
            Ok(Some(stat)) => stat,
            Ok(None) => return Ok(entry::Entry::Special),
            Err(reovim_host::Error::NotFound) => return Err(Error::Gone),
            Err(error) => return Err(map(error)),
        };
        let (device, number) = stat.identity;
        let id = entry::Identity { device, number };
        let dir = stat.kind == reovim_host::Kind::Dir;
        self.refresh_kind(ctx, rd, &path, dir)?;
        Ok(if dir {
            entry::Entry::Directory(id)
        } else {
            entry::Entry::File(id)
        })
    }
}

impl fs::Api for Fs {
    fn create(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        name: String,
    ) -> Result<Rd, Error> {
        self.make(ctx, rd, &name, false)
    }

    fn mkdir(
        &self,
        ctx: &dyn Calls,
        rd: Rd,
        name: String,
    ) -> Result<Rd, Error> {
        self.make(ctx, rd, &name, true)
    }
}

#[cfg(test)]
mod tests;

impl scan::Api for Fs {
    fn scan(
        &self,
        _: &dyn Calls,
        rd: Rd,
        args: scan::Scan,
    ) -> Result<scan::Page, Error> {
        if rd != args.root {
            return Err(Error::Invalid);
        }
        let (path, directory) = self.path(rd)?;
        if !directory {
            return Err(Error::Invalid);
        }
        self.scan_page(&path, &args.from)
    }
}
