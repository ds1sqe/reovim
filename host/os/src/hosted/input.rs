//! The hosted tty has one byte reader, independent of app work.

use alloc::collections::VecDeque;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::Error;
use crate::term::{Event, Key};

use super::{WakeReceiver, WakeSender, tty, wake_pair};

#[path = "decoder.rs"]
mod decoder;

const EVENTS: usize = 1024;
const READ: usize = 256;
const RESIZE_MS: u64 = 20;

static READER: Mutex<Option<Reader>> = Mutex::new(None);

struct Observed {
    event: Event,
    at: Instant,
}

struct Shared {
    events: Mutex<Receiver<Observed>>,
    credit: WakeSender,
    failed: AtomicBool,
    closed: AtomicBool,
    ready: WakeReceiver,
    size: Mutex<(u16, u16)>,
    unread: Mutex<Unread>,
}

/// Input that a wait took out of the reader's queue, in typed order.
#[derive(Default)]
struct Unread {
    kept: VecDeque<Observed>,
    /// When the words of the wait were put on the screen.
    said: Option<Instant>,
    /// The Ctrl-C typed in a row since then.
    stops: u8,
}

struct Reader {
    stop: Arc<AtomicBool>,
    wake: WakeSender,
    thread: JoinHandle<Result<(), Error>>,
    shared: Arc<Shared>,
}

pub(super) fn start() -> Result<(), Error> {
    if READER.lock().map_err(|_| Error::Io)?.is_some() {
        return Ok(());
    }
    let file = input_file()?;
    super::configure_input(&file)?;
    let reader = spawn(file, crossterm::terminal::size()?)?;
    let Ok(mut installed) = READER.lock() else {
        let _ = shutdown(reader);
        return Err(Error::Io);
    };
    *installed = Some(reader);
    drop(installed);
    Ok(())
}

fn input_file() -> std::io::Result<File> {
    let stdin = std::io::stdin();
    if rustix::termios::isatty(stdin.as_fd()) {
        return stdin.as_fd().try_clone_to_owned().map(File::from);
    }
    File::open("/dev/tty")
}

fn spawn(file: File, size: (u16, u16)) -> Result<Reader, Error> {
    let (send, receive) = mpsc::sync_channel(EVENTS);
    let (notify, ready) = wake_pair()?;
    let (wake, control) = wake_pair()?;
    let shared = Arc::new(Shared {
        events: Mutex::new(receive),
        credit: wake.clone(),
        failed: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        ready,
        size: Mutex::new(size),
        unread: Mutex::default(),
    });
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let held = shared.clone();
    let thread = thread::Builder::new()
        .name(String::from("reovim-input"))
        .spawn(move || run(file, &stopped, &control, &send, &notify, &held))?;
    Ok(Reader { stop, wake, thread, shared })
}

pub(super) fn stop() -> Result<(), Error> {
    let reader =
        READER.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    reader.map_or(Ok(()), shutdown)
}

fn shutdown(reader: Reader) -> Result<(), Error> {
    reader.stop.store(true, Ordering::Release);
    let notified = reader.wake.notify();
    if reader.thread.thread().id() == thread::current().id() {
        super::STOP.store(true, Ordering::Release);
        return Err(Error::Io);
    }
    let joined = reader.thread.join().map_err(|_| Error::Io)?;
    // A reader that saw the flag first has ended as asked, and dropped its
    // side of the wake-up. One whose terminal went away had ended by itself.
    if reader.shared.closed.load(Ordering::Acquire) {
        return notified.and(joined);
    }
    joined
}

fn run(
    file: File,
    stopped: &AtomicBool,
    control: &WakeReceiver,
    send: &SyncSender<Observed>,
    notify: &WakeSender,
    shared: &Shared,
) -> Result<(), Error> {
    let result = read(file, stopped, control, send, notify);
    shared.failed.store(result.is_err(), Ordering::Release);
    shared.closed.store(matches!(result, Ok(true)), Ordering::Release);
    let notified = notify.notify();
    result.map(|_| ()).and(notified)
}

fn read(
    mut file: File,
    stopped: &AtomicBool,
    control: &WakeReceiver,
    send: &SyncSender<Observed>,
    notify: &WakeSender,
) -> Result<bool, Error> {
    let mut decoder = decoder::Decoder::new();
    let mut bytes = [0; READ];
    let mut emit = |key, at| {
        enqueue(send, notify, stopped, control, Observed { event: key, at })
    };
    while !stopped.load(Ordering::Acquire) {
        decoder.expire(Instant::now(), &mut emit)?;
        let wait = decoder.deadline().map_or(u64::MAX, wait_ms);
        let ready = tty::ready(file.as_raw_fd(), wait, Some(control));
        if !read_step(
            ready,
            control,
            &mut file,
            &mut bytes,
            &mut decoder,
            &mut emit,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_step(
    ready: tty::Ready,
    control: &WakeReceiver,
    file: &mut File,
    bytes: &mut [u8; READ],
    decoder: &mut decoder::Decoder,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<bool, Error> {
    match ready {
        tty::Ready::Wake => control.received().map(|()| true),
        tty::Ready::Input => {
            let open = read_bytes(file, bytes, decoder, emit)?;
            // The app may have kept `emit` waiting: what came meanwhile
            // is not late.
            if decoder.deadline().is_some()
                && tty::ready(file.as_raw_fd(), 0, None) == tty::Ready::Input
            {
                decoder.more();
            }
            Ok(open)
        }
        tty::Ready::Gone => Ok(false),
        tty::Ready::Failed => Err(Error::Io),
        tty::Ready::Idle => Ok(true),
    }
}

fn wait_ms(deadline: Instant) -> u64 {
    let left = deadline.saturating_duration_since(Instant::now());
    u64::try_from(left.as_millis().saturating_add(1)).unwrap_or(u64::MAX)
}

fn read_bytes(
    file: &mut File,
    bytes: &mut [u8; READ],
    decoder: &mut decoder::Decoder,
    emit: &mut impl FnMut(Event, Instant) -> Result<(), Error>,
) -> Result<bool, Error> {
    let count = match file.read(bytes) {
        Ok(count) => count,
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
            return Ok(true);
        }
        Err(error) => return Err(error.into()),
    };
    let at = Instant::now();
    if count == 0 {
        if !rustix::termios::isatty(&*file) {
            return Ok(false);
        }
        return match tty::ready(file.as_raw_fd(), 0, None) {
            tty::Ready::Gone => Ok(false),
            tty::Ready::Failed => Err(Error::Io),
            _ => Ok(true),
        };
    }
    decoder.feed(&bytes[..count], at, emit)?;
    Ok(true)
}

fn enqueue(
    send: &SyncSender<Observed>,
    notify: &WakeSender,
    stopped: &AtomicBool,
    control: &WakeReceiver,
    mut observed: Observed,
) -> Result<(), Error> {
    while !stopped.load(Ordering::Acquire) {
        observed = match send.try_send(observed) {
            Ok(()) => return notify.notify(),
            Err(mpsc::TrySendError::Full(observed)) => observed,
            Err(mpsc::TrySendError::Disconnected(_)) => return Err(Error::Io),
        };
        if tty::ready(control.stream.as_raw_fd(), u64::MAX, None)
            != tty::Ready::Input
        {
            return Err(Error::Io);
        }
        control.received()?;
    }
    Ok(())
}

fn reading() -> Result<Arc<Shared>, Error> {
    let reader = READER.lock().map_err(|_| Error::Io)?;
    reader.as_ref().map(|reader| reader.shared.clone()).ok_or(Error::Io)
}

pub(super) fn unanswered(words: &str) -> Result<bool, Error> {
    let size = crossterm::terminal::size()?;
    waited(&*reading()?, words, size, &mut std::io::stdout())
}

fn waited(
    shared: &Shared,
    words: &str,
    (cols, rows): (u16, u16),
    out: &mut dyn Write,
) -> Result<bool, Error> {
    let mut unread = shared.unread.lock().map_err(|_| Error::Io)?;
    let Some(said) = unread.said else {
        let words: String = words.chars().take(usize::from(cols)).collect();
        // The cursor stays where the frame left it.
        write!(out, "\x1b7\x1b[{rows};1H\x1b[2K\x1b[7m{words}\x1b[0m\x1b8")?;
        out.flush()?;
        unread.said = Some(Instant::now());
        return Ok(false);
    };
    let events = shared.events.lock().map_err(|_| Error::Io)?;
    while let Ok(observed) = events.try_recv() {
        shared.credit.notify()?;
        let stop =
            observed.event == Event::Key(Key::Ctrl('c')) && observed.at >= said;
        unread.stops = u8::from(stop) * (unread.stops + 1);
        unread.kept.push_back(observed);
        if unread.stops == 2 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The owner reads again: it is to draw over the words of its wait.
fn resumed(shared: &Shared) -> Result<(), Error> {
    let mut unread = shared.unread.lock().map_err(|_| Error::Io)?;
    unread.stops = 0;
    let said = unread.said.take();
    drop(unread);
    if said.is_some() {
        *shared.size.lock().map_err(|_| Error::Io)? = (0, 0);
    }
    Ok(())
}

pub(super) fn poll(
    ms: u64,
    wake: Option<&WakeReceiver>,
) -> Result<Option<Event>, Error> {
    let shared = reading()?;
    resumed(&shared)?;
    if let Some(event) = take(&shared)? {
        return Ok(Some(event));
    }
    let ready = shared.ready.stream.as_raw_fd();
    match tty::ready(ready, ms.min(RESIZE_MS), wake) {
        tty::Ready::Input => shared.ready.received()?,
        tty::Ready::Wake => wake.ok_or(Error::Io)?.received()?,
        tty::Ready::Gone | tty::Ready::Failed => return Err(Error::Io),
        tty::Ready::Idle => {}
    }
    take(&shared)
}

fn take(shared: &Shared) -> Result<Option<Event>, Error> {
    if shared.failed.load(Ordering::Acquire) {
        return Err(Error::Io);
    }
    if shared.closed.load(Ordering::Acquire) {
        super::STOP.store(true, Ordering::Release);
    }
    if super::STOP.load(Ordering::Acquire) {
        return Ok(None);
    }
    let size = crossterm::terminal::size()?;
    let mut previous = shared.size.lock().map_err(|_| Error::Io)?;
    if *previous != size {
        *previous = size;
        return Ok(Some(Event::Resize));
    }
    drop(previous);
    received(shared)
}

fn received(shared: &Shared) -> Result<Option<Event>, Error> {
    if shared.failed.load(Ordering::Acquire) {
        return Err(Error::Io);
    }
    let kept = shared.unread.lock().map_err(|_| Error::Io)?.kept.pop_front();
    if let Some(observed) = kept {
        return Ok(Some(observed.event));
    }
    let received = shared.events.lock().map_err(|_| Error::Io)?.try_recv();
    let event = match received {
        Ok(observed) => {
            debug_assert!(observed.at <= Instant::now());
            shared.credit.notify()?;
            Some(observed.event)
        }
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => return Err(Error::Io),
    };
    if shared.failed.load(Ordering::Acquire) {
        return Err(Error::Io);
    }
    Ok(event)
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "input_cost.rs"]
mod cost;
