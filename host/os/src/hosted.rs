//! The std backend: `std::fs` and `SystemTime`, times in nanoseconds
//! since the Unix epoch.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, IsTerminal, Read, Seek, SeekFrom, Write};
use std::net::Shutdown;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
#[cfg(test)]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Once, OnceLock};
#[cfg(test)]
use std::time::Duration;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal;

use crate::link::FrameError;
use crate::term::{Event, Key};
use crate::{Entry, Error, Kind, Stat};

#[path = "hosted/input.rs"]
mod input;

#[cfg(target_os = "linux")]
pub fn thread_cpu() -> Result<u64, Error> {
    measured_clock(3)
}

#[cfg(target_os = "linux")]
pub fn monotonic_absolute() -> Result<u64, Error> {
    measured_clock(1)
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn measured_clock(clock: core::ffi::c_int) -> Result<u64, Error> {
    #[repr(C)]
    struct Timespec {
        seconds: core::ffi::c_long,
        nanos: core::ffi::c_long,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: core::ffi::c_int, time: *mut Timespec) -> i32;
    }
    let mut time = Timespec { seconds: 0, nanos: 0 };
    // The supported Linux clock IDs use this writable, aligned timespec.
    if unsafe { clock_gettime(clock, &raw mut time) } != 0 {
        return Err(Error::Io);
    }
    let seconds = u64::try_from(time.seconds).map_err(|_| Error::Io)?;
    let nanos = u64::try_from(time.nanos).map_err(|_| Error::Io)?;
    seconds
        .checked_mul(1_000_000_000)
        .and_then(|s| s.checked_add(nanos))
        .ok_or(Error::Io)
}

#[cfg(not(target_os = "linux"))]
pub const fn thread_cpu() -> Result<u64, Error> {
    Err(Error::Unsupported)
}

#[cfg(not(target_os = "linux"))]
pub const fn monotonic_absolute() -> Result<u64, Error> {
    Err(Error::Unsupported)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn thread_cpu_accounts_for_work_on_the_calling_thread() {
    let before = thread_cpu().unwrap();
    let mut value = 1u64;
    for i in 1..100_000u64 {
        value = core::hint::black_box(value.wrapping_mul(i));
    }
    core::hint::black_box(value);
    assert!(thread_cpu().unwrap() > before);
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::PermissionDenied => Self::Denied,
            ErrorKind::AlreadyExists => Self::Exists,
            _ => Self::Io,
        }
    }
}

fn kind(meta: &Metadata) -> Option<Kind> {
    if meta.is_dir() {
        Some(Kind::Dir)
    } else if meta.is_file() {
        Some(Kind::File)
    } else {
        None
    }
}

pub use crate::counting::heap;

fn nanos(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
}

/// One `list` row, or `None` for a name or kind the seam cannot say.
fn entry(entry: &std::fs::DirEntry) -> Option<Entry> {
    let name = entry.file_name().to_str()?.to_string();
    let kind = kind(&entry.path().metadata().ok()?)?;
    Some(Entry { name, kind })
}

pub fn list(dir: &str) -> Result<Vec<Entry>, Error> {
    let mut entries = Vec::new();
    for found in std::fs::read_dir(dir)? {
        entries.extend(entry(&found?));
    }
    Ok(entries)
}

pub fn stat(path: &str) -> Result<Stat, Error> {
    metadata(path)?.ok_or(Error::Io)
}

pub fn metadata(path: &str) -> Result<Option<Stat>, Error> {
    let meta = std::fs::metadata(path)?;
    Ok(kind(&meta).map(|kind| stamp(path, &meta, kind)))
}

fn stamp(path: &str, meta: &Metadata, kind: Kind) -> Stat {
    Stat {
        kind,
        len: meta.len(),
        identity: (meta.dev(), meta.ino()),
        read_only: rustix::fs::access(path, rustix::fs::Access::WRITE_OK)
            .is_err(),
        mtime: meta.modified().map(nanos).unwrap_or_default(),
    }
}

pub fn regular(path: &str) -> Result<Option<Stat>, Error> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() {
        return Ok(None);
    }
    Ok(Some(stamp(path, &meta, Kind::File)))
}

/// One opened file, read to EOF without a separate pathname stat.
pub fn read_all(path: &str) -> Result<Vec<u8>, Error> {
    std::fs::read(path).map_err(Error::from)
}

pub fn read(path: &str, at: u64, len: usize) -> Result<Vec<u8>, Error> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(at))?;
    let mut bytes = Vec::new();
    file.take(len as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn write(path: &str, at: u64, bytes: &[u8]) -> Result<usize, Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)?;
    file.set_len(at + bytes.len() as u64)?;
    Ok(bytes.len())
}

/// A sibling temporary renamed over the path, synced first. A symlink,
/// a file with more than one link, or a directory that refuses the
/// temporary gets the bytes in place, as Vim's `backupcopy=auto` does.
pub fn replace(path: &str, bytes: &[u8]) -> Result<(), Error> {
    let _reservation = reserved(path, 0)?;
    replace_inner(path, bytes, |_| Ok(())).map(drop)
}

fn replace_error(error: io::Error) -> Error {
    match error.kind() {
        ErrorKind::IsADirectory => Error::IsDirectory,
        _ => error.into(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplaceStep {
    Written,
    Synced,
    Installed,
}

fn replace_inner(
    path: &str,
    bytes: &[u8],
    mut observe: impl FnMut(ReplaceStep) -> io::Result<()>,
) -> Result<Stat, Error> {
    let old = std::fs::symlink_metadata(path).ok();
    let linked = old
        .as_ref()
        .is_some_and(|m| m.file_type().is_symlink() || m.nlink() > 1);
    let temporary = alloc::format!("{path}.{}~", std::process::id());
    let fresh = if linked {
        None
    } else {
        OpenOptions::new().write(true).create_new(true).open(&temporary).ok()
    };
    let Some(mut file) = fresh else {
        return write_in_place(path, true, &mut observe, |file| {
            file.write_all(bytes)?;
            Ok(bytes.len() as u64)
        });
    };
    let done = file
        .write_all(bytes)
        .and_then(|()| observe(ReplaceStep::Written))
        .and_then(|()| {
            install_temporary(path, &temporary, &file, old, false, &mut observe)
        });
    if done.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    done.map_err(replace_error)
}

fn write_in_place(
    path: &str,
    create: bool,
    observe: &mut impl FnMut(ReplaceStep) -> io::Result<()>,
    write: impl FnOnce(&mut File) -> io::Result<u64>,
) -> Result<Stat, Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)
        .map_err(replace_error)?;
    let length = write(&mut file)?;
    file.set_len(length)?;
    let installed = stamp(path, &file.metadata()?, Kind::File);
    observe(ReplaceStep::Written)?;
    file.sync_all()?;
    observe(ReplaceStep::Synced)?;
    Ok(installed)
}

fn install_temporary(
    path: &str,
    temporary: &str,
    file: &File,
    old: Option<Metadata>,
    exclusive: bool,
    mut observe: impl FnMut(ReplaceStep) -> io::Result<()>,
) -> io::Result<Stat> {
    if let Some(meta) = old {
        std::fs::set_permissions(temporary, meta.permissions())?;
    }
    let installed = stamp(temporary, &file.metadata()?, Kind::File);
    file.sync_all()?;
    observe(ReplaceStep::Synced)?;
    if exclusive {
        // Link only the completed file. A competing creator wins intact.
        std::fs::hard_link(temporary, path)?;
        std::fs::remove_file(temporary)?;
    } else {
        std::fs::rename(temporary, path)?;
    }
    observe(ReplaceStep::Installed)?;
    let parent = Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    File::open(parent)?.sync_all()?;
    Ok(installed)
}

#[path = "staged.rs"]
mod staged;
pub use staged::{Staged, start_copy, start_new, start_staged};

const MAX_REPLACEMENTS: usize = 64;
const MAX_REPLACEMENT_BYTES: usize = 64 << 20;

static REPLACING: Mutex<
    alloc::collections::BTreeMap<std::path::PathBuf, usize>,
> = Mutex::new(alloc::collections::BTreeMap::new());

struct Reservation(std::path::PathBuf);

fn reserved(path: &str, bytes: usize) -> Result<Reservation, Error> {
    let path = std::fs::canonicalize(path).or_else(|_| {
        let path = Path::new(path);
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Ok::<_, io::Error>(
            std::fs::canonicalize(parent)?.join(
                path.file_name()
                    .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?,
            ),
        )
    })?;
    let mut paths = REPLACING.lock().map_err(|_| Error::Io)?;
    let held: usize = paths.values().sum();
    if paths.len() >= MAX_REPLACEMENTS
        || bytes > MAX_REPLACEMENT_BYTES.saturating_sub(held)
        || paths.contains_key(&path)
    {
        return Err(Error::Io);
    }
    paths.insert(path.clone(), bytes);
    drop(paths);
    Ok(Reservation(path))
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(mut paths) = REPLACING.lock() {
            paths.remove(&self.0);
        }
    }
}

pub struct Replacement {
    job: crate::job::Job<Result<Stat, Error>>,
    result: Option<Result<Stat, Error>>,
}

impl Replacement {
    pub fn poll(&mut self) -> Option<Result<Stat, Error>> {
        if self.result.is_none() {
            self.result = match self.job.poll() {
                Ok(result) => result,
                Err(error) => Some(Err(error)),
            };
        }
        self.result
    }
}

pub fn start_replace(path: &str, bytes: Vec<u8>) -> Result<Replacement, Error> {
    let owned = path.to_string();
    background_replace(path, bytes.len(), move || {
        replace_inner(&owned, &bytes, |_| Ok(()))
    })
}

fn background_replace(
    path: &str,
    bytes: usize,
    write: impl FnOnce() -> Result<Stat, Error> + Send + 'static,
) -> Result<Replacement, Error> {
    let reservation = reserved(path, bytes)?;
    let job = crate::job::start(bytes, move || {
        let result = write();
        drop(reservation);
        result
    })?;
    Ok(Replacement { job, result: None })
}

#[cfg(test)]
#[path = "replace_tests.rs"]
mod replace_tests;

pub fn create(path: &str) -> Result<(), Error> {
    OpenOptions::new().write(true).create_new(true).open(path)?;
    Ok(())
}

pub fn mkdir(path: &str) -> Result<(), Error> {
    Ok(std::fs::create_dir(path)?)
}

pub fn remove(path: &str) -> Result<(), Error> {
    Ok(std::fs::remove_file(path)?)
}

pub fn now() -> u64 {
    nanos(SystemTime::now())
}

pub fn monotonic() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = *ORIGIN.get_or_init(Instant::now);
    monotonic_at(origin, Instant::now())
}

fn monotonic_at(origin: Instant, at: Instant) -> u64 {
    u64::try_from(at.duration_since(origin).as_nanos()).unwrap_or(u64::MAX)
}

pub struct Listener(UnixListener);
pub struct Link(UnixStream);

#[derive(Clone)]
pub struct WakeSender {
    writer: Arc<WakeWriter>,
    state: Arc<WakeState>,
}

struct WakeWriter {
    stream: UnixStream,
}

impl Drop for WakeWriter {
    fn drop(&mut self) {
        // A child may retain an incidental descriptor after typed owners leave.
        let _ = self.stream.shutdown(std::net::Shutdown::Write);
    }
}

pub struct WakeReceiver {
    stream: UnixStream,
    state: Arc<WakeState>,
}

struct WakeState {
    pending: AtomicBool,
    closed: AtomicBool,
}

pub fn wake_pair() -> Result<(WakeSender, WakeReceiver), Error> {
    let (send, recv) = UnixStream::pair()?;
    send.set_nonblocking(true)?;
    recv.set_nonblocking(true)?;
    let state = Arc::new(WakeState {
        pending: AtomicBool::new(false),
        closed: AtomicBool::new(false),
    });
    Ok((
        WakeSender {
            writer: Arc::new(WakeWriter { stream: send }),
            state: state.clone(),
        },
        WakeReceiver { stream: recv, state },
    ))
}

impl WakeSender {
    pub fn notify(&self) -> Result<(), Error> {
        if self.state.closed.load(Ordering::Acquire) {
            return Err(Error::Io);
        }
        if self.state.pending.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Err(error) = (&self.writer.stream).write_all(&[1]) {
            self.state.pending.store(false, Ordering::Release);
            return Err(error.into());
        }
        Ok(())
    }
}

impl WakeReceiver {
    pub fn wait(&mut self, ms: u64) -> Result<bool, Error> {
        let began = Instant::now();
        loop {
            let elapsed =
                u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
            match tty::ready(-1, ms.saturating_sub(elapsed), Some(self)) {
                tty::Ready::Wake => return self.consume().map(|()| true),
                tty::Ready::Idle if elapsed >= ms => return Ok(false),
                tty::Ready::Idle => (),
                _ => return Err(Error::Io),
            }
        }
    }

    fn consume(&mut self) -> Result<(), Error> {
        receive_notification(&mut self.stream, &self.state)
    }

    fn received(&self) -> Result<(), Error> {
        receive_notification(&mut &self.stream, &self.state)
    }
}

fn receive_notification(
    reader: &mut impl Read,
    state: &WakeState,
) -> Result<(), Error> {
    let mut byte = [0];
    let read = reader.read(&mut byte)?;
    state.pending.store(false, Ordering::Release);
    if read == 0 { Err(Error::Io) } else { Ok(()) }
}

impl Drop for WakeReceiver {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::Release);
    }
}

pub fn listen(name: &str) -> Result<Listener, Error> {
    if Path::new(name).exists() {
        std::fs::remove_file(name)?;
    }
    Ok(Listener(UnixListener::bind(name)?))
}

pub fn accept(listener: &Listener) -> Result<Link, Error> {
    Ok(Link(listener.0.accept()?.0))
}

pub fn open(name: &str) -> Result<Link, Error> {
    Ok(Link(UnixStream::connect(name)?))
}

/// `u32` little-endian length, then the bytes.
pub fn send(link: &Link, bytes: &[u8], limit: usize) -> Result<(), FrameError> {
    if bytes.len() > limit {
        return Err(FrameError::Invalid);
    }
    let len = u32::try_from(bytes.len()).map_err(|_| FrameError::Invalid)?;
    let mut stream = &link.0;
    stream.write_all(&len.to_le_bytes()).map_err(Error::from)?;
    stream.write_all(bytes).map_err(Error::from)?;
    Ok(())
}

pub fn recv(link: &Link, limit: usize) -> Result<Vec<u8>, FrameError> {
    let mut stream = &link.0;
    let mut head = [0; 4];
    stream.read_exact(&mut head).map_err(Error::from)?;
    let len = usize::try_from(u32::from_le_bytes(head))
        .map_err(|_| FrameError::Invalid)?;
    if len > limit {
        let _ = stream.shutdown(Shutdown::Both);
        return Err(FrameError::Invalid);
    }
    let mut bytes = alloc::vec![0; len];
    stream.read_exact(&mut bytes).map_err(Error::from)?;
    Ok(bytes)
}

pub fn close(link: Link) {
    drop(link);
}

pub fn shutdown(link: &Link) -> Result<(), Error> {
    link.0.shutdown(Shutdown::Both).map_err(Error::from)
}

/// The dynamic loader: three libc calls.
#[allow(unsafe_code)]
mod dl {
    use alloc::ffi::CString;
    use core::ffi::{c_char, c_int, c_void};

    use crate::Error;

    const RTLD_NOW: c_int = 2;

    unsafe extern "C" {
        fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    /// One `dlopen` handle.
    pub struct Library(*mut c_void);

    // SAFETY: the immutable loader handle is MT-safe; its final owner closes
    // it only after all users of its code and data have released their pin.
    unsafe impl Send for Library {}
    // SAFETY: as above; a library handle does not share a Module's state.
    unsafe impl Sync for Library {}

    impl Drop for Library {
        fn drop(&mut self) {
            // SAFETY: `0` came from a successful `dlopen` and is closed
            // once, here.
            unsafe { dlclose(self.0) };
        }
    }

    pub fn load(path: &str) -> Result<Library, Error> {
        if std::fs::metadata(path).is_err() {
            return Err(Error::NotFound);
        }
        let path = CString::new(path).map_err(|_| Error::Io)?;
        // SAFETY: `path` is NUL-terminated; the caller trusts the file.
        let handle = unsafe { dlopen(path.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(Error::Io);
        }
        Ok(Library(handle))
    }

    pub fn symbol(
        library: &Library,
        name: &core::ffi::CStr,
    ) -> Result<*const c_void, Error> {
        // SAFETY: the handle is live and the name NUL-terminated.
        let symbol = unsafe { dlsym(library.0, name.as_ptr()) };
        if symbol.is_null() {
            return Err(Error::Unsupported);
        }
        Ok(symbol.cast_const())
    }
}

pub use dl::{Library, load, symbol};

/// `$XDG_RUNTIME_DIR`, else `/tmp/reovim-<uid>`; made if missing.
pub fn runtime() -> Result<String, Error> {
    let dir = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(dir) if !dir.is_empty() => dir,
        _ => {
            let uid = std::fs::metadata("/proc/self")?.uid();
            alloc::format!("/tmp/reovim-{uid}")
        }
    };
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The config directory is selected without creating it.
pub fn config() -> Result<String, Error> {
    config_of(std::env::var("XDG_CONFIG_HOME").ok(), std::env::var("HOME").ok())
        .ok_or(Error::NotFound)
}

fn config_of(xdg: Option<String>, home: Option<String>) -> Option<String> {
    xdg.filter(|path| Path::new(path).is_absolute()).or_else(|| {
        let home = home.filter(|path| !path.is_empty())?;
        Path::new(&home).join(".config").into_os_string().into_string().ok()
    })
}

pub fn work() -> Result<String, Error> {
    let dir = std::env::current_dir()?;
    dir.into_os_string().into_string().map_err(|_| Error::Io)
}

pub fn is_tty() -> bool {
    std::io::stdin().is_terminal()
}

pub fn is_tty_out() -> bool {
    std::io::stdout().is_terminal()
}

/// Set by SIGTERM or SIGHUP; `poll` ends and `stopped` says so.
static STOP: AtomicBool = AtomicBool::new(false);
/// Set by SIGINT, and taken by `interrupted`; nothing else reads it,
/// so a loop that does not ask keeps the default it never installed.
static INTERRUPT: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SUSPEND: AtomicBool = AtomicBool::new(false);
static INSTALLED: Once = Once::new();
static CATCHING: Once = Once::new();

std::thread_local! {
    static PENDING_KEY: core::cell::Cell<Option<Key>> =
        const { core::cell::Cell::new(None) };

}

/// Raw mode on the alternate screen. The first call installs the
/// panic hook and the signal handlers.
pub fn enter() -> Result<(), Error> {
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = leave();
            previous(info);
        }));
        sig::install();
    });
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    if let Err(error) = terminal::enable_raw_mode() {
        ACTIVE.store(false, Ordering::Release);
        return Err(error.into());
    }
    if let Err(error) = input::start() {
        let _ = leave();
        return Err(error);
    }
    if let Err(error) = screen(b"\x1b[?1049h\x1b[>1u\x1b[?u") {
        let _ = leave();
        return Err(error.into());
    }
    Ok(())
}

fn configure_input(fd: impl std::os::fd::AsFd) -> io::Result<()> {
    use rustix::termios::{OptionalActions, SpecialCodeIndex};

    let mut mode = rustix::termios::tcgetattr(&fd)?;
    // A live readiness observation must never make the reader wait for bytes.
    mode.special_codes[SpecialCodeIndex::VMIN] = 0;
    mode.special_codes[SpecialCodeIndex::VTIME] = 0;
    rustix::termios::tcsetattr(fd, OptionalActions::Now, &mode)?;
    Ok(())
}

/// The cursor shown in the shape the terminal chooses, the main
/// screen, cooked mode.
pub fn leave() -> Result<(), Error> {
    if !ACTIVE.swap(false, Ordering::Relaxed) {
        return Ok(());
    }
    let stopped = input::stop();
    let pointer = capture_pointer(false);
    let screen = screen(b"\x1b[<u\x1b[?25h\x1b[0 q\x1b[?1049l");
    let mode = terminal::disable_raw_mode();
    stopped?;
    pointer?;
    screen?;
    mode?;
    Ok(())
}

pub fn capture_pointer(enabled: bool) -> Result<(), Error> {
    let bytes = if enabled {
        b"\x1b[?1002h\x1b[?1006h"
    } else {
        b"\x1b[?1006l\x1b[?1002l"
    };
    screen(bytes).map_err(Into::into)
}

fn screen(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(bytes)?;
    out.flush()
}

pub fn stopped() -> bool {
    STOP.load(Ordering::Relaxed)
}

pub fn catch_interrupt() {
    CATCHING.call_once(sig::interrupt_install);
}

pub fn interrupted() -> bool {
    INTERRUPT.swap(false, Ordering::Relaxed)
}

/// SIGTERM and SIGHUP store one bool, SIGINT another; the loop leaves
/// the normal way. SIGINT is installed on its own, by whoever waits
/// for it: a process that never asks keeps the default death, which is
/// what a tui in raw mode, where Ctrl-C is a key, wants.
#[allow(unsafe_code)]
mod sig {
    use core::ffi::c_int;
    use core::sync::atomic::Ordering;

    const SIGHUP: c_int = 1;
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    const SIGSTOP: c_int = 19;
    const SIGTSTP: c_int = 20;

    unsafe extern "C" {
        fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
        fn raise(sig: c_int) -> c_int;
    }

    extern "C" fn stop(_: c_int) {
        super::STOP.store(true, Ordering::Relaxed);
    }

    extern "C" fn interrupt(_: c_int) {
        super::INTERRUPT.store(true, Ordering::Relaxed);
    }

    extern "C" fn suspend(_: c_int) {
        super::SUSPEND.store(true, Ordering::Relaxed);
    }

    pub fn pause() -> Result<(), super::Error> {
        // SAFETY: SIGSTOP stops this process after terminal cleanup;
        // execution continues here when the job receives SIGCONT.
        if unsafe { raise(SIGSTOP) } != 0 {
            return Err(super::Error::Io);
        }
        Ok(())
    }

    pub fn install() {
        // SAFETY: `stop` stores one bool and calls nothing, so it may
        // run at any point; the old handlers are not needed back.
        unsafe {
            signal(SIGHUP, stop);
            signal(SIGTERM, stop);
            signal(SIGTSTP, suspend);
        }
    }

    pub fn interrupt_install() {
        // SAFETY: as `install`; `interrupt` stores one bool.
        unsafe {
            signal(SIGINT, interrupt);
        }
    }
}

/// The tty's own state, since crossterm only ever asks for input.
#[allow(unsafe_code)]
mod tty {
    use core::ffi::{c_int, c_short, c_ulong};
    use std::os::fd::AsRawFd;

    use super::WakeReceiver;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Ready {
        Idle,
        Input,
        Gone,
        Wake,
        Failed,
    }

    const POLLIN: c_short = 0x001;
    /// What the kernel sets whether or not it was asked for: `POLLERR`,
    /// `POLLHUP`, `POLLNVAL`.
    const GONE: c_short = 0x008 | 0x010 | 0x020;

    #[repr(C)]
    struct Pollfd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }

    unsafe extern "C" {
        fn poll(fds: *mut Pollfd, count: c_ulong, ms: c_int) -> c_int;
    }

    pub(super) fn ready(
        input: c_int,
        ms: u64,
        wake: Option<&WakeReceiver>,
    ) -> Ready {
        let wake_fd = wake.map_or(-1, |wake| wake.stream.as_raw_fd());
        let mut fds = [
            Pollfd { fd: input, events: POLLIN, revents: 0 },
            Pollfd { fd: wake_fd, events: POLLIN, revents: 0 },
        ];
        let ms = c_int::try_from(ms).unwrap_or(c_int::MAX);
        // SAFETY: both entries are initialized; poll writes only revents.
        let count = unsafe { poll(fds.as_mut_ptr(), 2, ms) };
        if count < 0 {
            return poll_failure();
        }
        if count == 0 {
            return Ready::Idle;
        }
        if fds[0].revents & GONE != 0 {
            return Ready::Gone;
        }
        if fds[0].revents & POLLIN != 0 {
            return Ready::Input;
        }
        if fds[1].revents & (POLLIN | GONE) != 0 {
            return Ready::Wake;
        }
        Ready::Idle
    }

    fn poll_failure() -> Ready {
        if std::io::Error::last_os_error().kind()
            == std::io::ErrorKind::Interrupted
        {
            Ready::Idle
        } else {
            Ready::Failed
        }
    }
}

/// One event from the bounded hosted reader; app work cannot delay decoding.
pub fn poll(ms: u64) -> Result<Option<Event>, Error> {
    poll_with(ms, None)
}

pub fn poll_woken(
    ms: u64,
    wake: &WakeReceiver,
) -> Result<Option<Event>, Error> {
    poll_with(ms, Some(wake))
}

fn poll_with(
    ms: u64,
    wake: Option<&WakeReceiver>,
) -> Result<Option<Event>, Error> {
    if stopped() {
        return Ok(None);
    }
    if SUSPEND.swap(false, Ordering::Relaxed) {
        leave()?;
        sig::pause()?;
        enter()?;
        return Ok(Some(Event::Resize));
    }
    input::poll(ms, wake)
}

pub fn size() -> Result<(u16, u16), Error> {
    Ok(terminal::size()?)
}

fn decode(key: KeyEvent) -> Option<Key> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let decoded = match key.code {
        KeyCode::Char(c) if ctrl => Key::Ctrl(c.to_ascii_lowercase()),
        KeyCode::Char(c) if alt => Key::Alt(c),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter if key.modifiers == KeyModifiers::SHIFT => {
            Key::ShiftEnter
        }
        KeyCode::Enter if key.modifiers == KeyModifiers::CONTROL => {
            Key::CtrlEnter
        }
        KeyCode::Enter if key.modifiers.is_empty() => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Esc => Key::Esc,
        _ => return None,
    };
    if ctrl && alt && matches!(decoded, Key::Ctrl(_)) {
        PENDING_KEY.with(|pending| pending.set(Some(decoded)));
        return Some(Key::Esc);
    }
    Some(decoded)
}

pub fn names(
    dir: &str,
    entries: usize,
    bytes: usize,
) -> Result<Vec<String>, crate::fs::NamesError> {
    use crate::fs::NamesError;
    let mut names = Vec::new();
    let mut seen = 0;
    let mut held = 0;
    for entry in
        std::fs::read_dir(dir).map_err(|e| NamesError::Host(e.into()))?
    {
        let entry = entry.map_err(|e| NamesError::Host(e.into()))?;
        seen += 1;
        if seen > entries {
            return Err(NamesError::NoSpace);
        }
        let Ok(name) = entry.file_name().into_string() else { continue };
        held += name.len();
        if held > bytes {
            return Err(NamesError::NoSpace);
        }
        names.push(name);
    }
    Ok(names)
}

#[cfg(test)]
#[path = "wake_tests.rs"]
mod wake_tests;

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::decode;
    use crate::term::Key;

    #[test]
    fn config_is_xdg_where_absolute_else_home() {
        let cases = [
            (Some("/x"), Some("/home/me"), Some("/x")),
            (Some(""), Some("/home/me"), Some("/home/me/.config")),
            (Some("relative"), Some("/home/me"), Some("/home/me/.config")),
            (None, Some("/home/me"), Some("/home/me/.config")),
            (Some("/x"), None, Some("/x")),
            (None, None, None),
            (Some("relative"), None, None),
            (None, Some(""), None),
        ];
        for (xdg, home, expected) in cases {
            let actual = super::config_of(
                xdg.map(alloc::string::String::from),
                home.map(alloc::string::String::from),
            );
            assert_eq!(actual.as_deref(), expected);
        }
    }

    /// ESC buffered with a key is read as Alt. Vim has no Alt-Control
    /// binding, so preserve both keys instead of discarding Escape.
    /// Plain Alt keeps its existing meaning.
    #[test]
    fn buffered_escape_control_and_text_keep_their_order() {
        let control = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let first = decode(KeyEvent::new(KeyCode::Char('o'), control));
        let second = super::PENDING_KEY.with(core::cell::Cell::take);
        let third =
            decode(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(
            [first, second, third],
            [Some(Key::Esc), Some(Key::Ctrl('o')), Some(Key::Char('x'))],
        );
        assert_eq!(super::PENDING_KEY.with(core::cell::Cell::take), None);
    }

    #[test]
    fn enter_modifiers_are_never_plain_enter() {
        let cases = [
            (KeyModifiers::NONE, Some(Key::Enter)),
            (KeyModifiers::SHIFT, Some(Key::ShiftEnter)),
            (KeyModifiers::CONTROL, Some(Key::CtrlEnter)),
            (KeyModifiers::ALT, None),
            (KeyModifiers::CONTROL | KeyModifiers::SHIFT, None),
            (KeyModifiers::CONTROL | KeyModifiers::ALT, None),
        ];
        for (modifiers, expected) in cases {
            assert_eq!(
                decode(KeyEvent::new(KeyCode::Enter, modifiers)),
                expected,
            );
        }
        let release = KeyEvent::new_with_kind(
            KeyCode::Enter,
            KeyModifiers::SHIFT,
            crossterm::event::KeyEventKind::Release,
        );
        assert_eq!(decode(release), None);
    }

    #[test]
    fn monotonic_ticks_advance_across_a_backwards_wall_clock_change() {
        let instant = std::time::Instant::now();
        let sample =
            |wall, at| (super::nanos(wall), super::monotonic_at(instant, at));
        let before = sample(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(100),
            instant,
        );
        let after = sample(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(10),
            instant + std::time::Duration::from_secs(3),
        );
        assert!(after.0 < before.0, "simulated wall time moved backwards");
        assert_eq!(after.1 - before.1, 3_000_000_000);
    }

    #[test]
    fn decode_reads_alt() {
        assert_eq!(
            decode(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT)),
            Some(Key::Alt('x')),
        );
        assert_eq!(
            decode(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            None,
        );
    }
}

#[path = "source.rs"]
mod source;
pub use source::Source;
