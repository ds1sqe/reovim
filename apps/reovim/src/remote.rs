//! A bounded socket worker; the Client's frame thread never performs IO.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{
    self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError,
};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use reovim_client::{Carrier, Client, Fault};
use reovim_host::link::{self, Link};
use reovim_host::{clock, term};
use reovim_kernel_interface::{Error, Rd, wire::MAX_FRAME_BYTES};

use crate::Fail;

/// How long a wait for a reply sleeps before it looks for a signal.
const TICK: Duration = Duration::from_millis(20);
/// How long a wait lasts before the row speaks of it.
pub const LONG: Duration = Duration::from_secs(1);
/// The row while the Server is silent, for the editor and the cli.
pub const SILENT: &str = "The server does not answer. Ctrl-C twice leaves.";
/// The row while the Server answers, but the keys wait long for it.
pub const SLOW: &str = "The server is slow. Ctrl-C twice leaves.";
/// The row while the Server waits for the editor that has the answer.
const PENDING: &str = "Waiting for another editor. Ctrl-C twice leaves.";
/// The row while the Server has not heard that the last link ended.
pub const REJOINING: &str = "Reconnecting to the server. Ctrl-C twice leaves.";

/// Whether Ctrl-C ended a wait for an answer.
static LEFT: AtomicBool = AtomicBool::new(false);

/// Whether this Client was left during a wait for an answer.
pub fn left() -> bool {
    LEFT.load(Ordering::Relaxed)
}

/// How long the keys wait for a Server that answers before the row says so.
pub const SLOWLY: Duration = Duration::from_secs(5);

thread_local! {
    /// How long a command has waited for the Server, reply by reply. The
    /// editor's own work is not counted.
    static WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// The keys have their turn: no command keeps the thread.
pub fn turned() {
    WAITED.set(Duration::ZERO);
}

/// The command waited for `took` more. Whether that is long by now.
fn waited(took: Duration) -> bool {
    WAITED.set(WAITED.get().saturating_add(took));
    WAITED.get() >= SLOWLY
}

/// Leave as [`left`] tells, where no wait keeps the thread.
pub fn leave() {
    LEFT.store(true, Ordering::Relaxed);
}

/// Say what a long wait is for, and look for the Ctrl-C that end it.
/// A failed terminal is found by the next read of it.
fn long(words: &str) {
    LEFT.fetch_or(term::unanswered(words) == Ok(true), Ordering::Relaxed);
}

/// The waits of the owner since it last asked for a key. A long command
/// is many replies that come at once: each of them ends the silence. A
/// slow Server's do not, however short each wait is.
#[derive(Default)]
struct Silence {
    ticks: u32,
    asked: u64,
}

impl Silence {
    /// One more tick without a reply; true from a second on.
    const fn tick(&mut self, asked: u64) -> bool {
        if self.asked != asked {
            *self = Self { ticks: 0, asked };
        }
        self.ticks = self.ticks.saturating_add(1);
        self.ticks as u128 * TICK.as_millis() >= LONG.as_millis()
    }
}

enum Command {
    /// They go out together; the replies come in their order.
    Frames(Vec<Vec<u8>>),
    Reconnect,
}

type Reply = Result<Vec<u8>, Fault>;

struct Interrupt {
    stopped: bool,
    link: Arc<Link>,
}

pub struct Remote {
    send: SyncSender<Command>,
    receive: Receiver<Reply>,
    /// A reply that came while [`Carrier::wait`] waited.
    ready: Option<Reply>,
    interrupt: Arc<Mutex<Interrupt>>,
    silence: Silence,
    /// Since when one request, or the return to the Server, is put off.
    pending: Option<Instant>,
    /// Whether the last reply was to ask again.
    paused: bool,
}

impl Remote {
    /// A Client on whoever listens at `socket`, connected as `credential`.
    pub fn client(
        socket: &str,
        credential: Vec<u8>,
        session: Option<Rd>,
    ) -> Result<Client, Fail> {
        let (remote, _) = Self::open(socket)?;
        Ok(Client::connect(
            Box::new(remote),
            credential,
            session,
            clock::monotonic,
        )?)
    }

    fn open(socket: &str) -> Result<(Self, JoinHandle<()>), Fail> {
        let link = Arc::new(link::open(socket)?);
        let interrupt = Arc::new(Mutex::new(Interrupt {
            stopped: false,
            link: link.clone(),
        }));
        let (send, commands) = mpsc::sync_channel(1);
        let (replies, receive) = mpsc::sync_channel(1);
        let socket = socket.to_string();
        let control = interrupt.clone();
        let worker = thread::Builder::new()
            .name("reovim-carrier".into())
            .spawn(move || {
                io_loop(link, &socket, &commands, &replies, &control);
            })
            .map_err(|_| Fail::Client(Error::NoSpace.into()))?;
        let remote = Self {
            send,
            receive,
            ready: None,
            interrupt,
            silence: Silence::default(),
            pending: None,
            paused: false,
        };
        Ok((remote, worker))
    }

    /// A frame went out. Only one behind a pause asks the same again.
    fn follows(&mut self) {
        if !std::mem::take(&mut self.paused) {
            self.pending = None;
        }
    }

    /// Between two of the same question, for `words` once it is long.
    fn put_off(&mut self, words: &str, pause: Duration) {
        self.paused = true;
        if self.pending.get_or_insert_with(Instant::now).elapsed() >= LONG {
            long(words);
        }
        thread::sleep(pause);
    }

    fn command(&self, command: Command) -> Result<(), Fault> {
        if term::stopped() {
            return Err(Fault::Carrier);
        }
        match self.send.try_send(command) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(Error::Busy.into()),
            Err(TrySendError::Disconnected(_)) => Err(Fault::Carrier),
        }
    }

    fn blocking_send(&self, command: Command) -> Result<(), Fault> {
        // A signal ends this Client, including any attempted reconnect.
        if term::stopped() {
            return Err(Fault::Carrier);
        }
        self.send.send(command).map_err(|_| Fault::Carrier)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let mut interrupt = self
            .interrupt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        interrupt.stopped = true;
        let _ = link::shutdown(&interrupt.link);
    }
}

impl Carrier for Remote {
    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(Error::Invalid.into());
        }
        self.command(Command::Frames(vec![bytes]))?;
        self.follows();
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        if let Some(reply) = self.ready.take() {
            return reply.map(Some);
        }
        match self.receive.try_recv() {
            Ok(reply) => reply.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Fault::Carrier),
        }
    }

    fn reconnect_owned(&mut self) -> Result<(), Fault> {
        self.command(Command::Reconnect)
    }

    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        let reply = self.exchange_all(&[bytes.to_vec()]).pop();
        reply.unwrap_or(Err(Fault::Carrier))
    }

    fn exchange_all(
        &mut self,
        frames: &[Vec<u8>],
    ) -> Vec<Result<Vec<u8>, Fault>> {
        if frames.iter().any(|bytes| bytes.len() > MAX_FRAME_BYTES) {
            return vec![Err(Error::Invalid.into())];
        }
        self.follows();
        if let Err(fault) = self.blocking_send(Command::Frames(frames.to_vec()))
        {
            return vec![Err(fault)];
        }
        let mut replies = Vec::new();
        while replies.len() < frames.len()
            && replies.last().is_none_or(Result::is_ok)
        {
            let (receive, asked) = (&self.receive, term::asked());
            let wait = || receive.recv_timeout(TICK);
            replies.push(wait_for_reply(&mut self.silence, asked, wait));
        }
        replies
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.blocking_send(Command::Reconnect)
    }

    fn rejoining(&mut self) {
        self.put_off(REJOINING, TICK);
    }

    fn pause(&mut self) {
        self.put_off(PENDING, Duration::from_millis(1));
    }

    fn wait(&mut self) {
        if self.ready.is_none() {
            let wait = Duration::from_millis(1);
            let from = Instant::now();
            self.ready = self.receive.recv_timeout(wait).ok();
            let _ = waited(from.elapsed()).then(|| long(SLOW));
        }
    }
}

// Each tick checks for a signal. Keep waiting for the same reply without
// putting a deadline on the exchange or sending the request again.
fn wait_for_reply(
    silence: &mut Silence,
    asked: u64,
    mut receive: impl FnMut() -> Result<Reply, RecvTimeoutError>,
) -> Reply {
    let mut at_once = true;
    while !term::stopped() {
        match receive() {
            Ok(reply) => {
                silence.ticks *= u32::from(!at_once);
                return reply;
            }
            Err(RecvTimeoutError::Timeout) => {
                at_once = false;
                let _ = silence.tick(asked).then(|| long(SILENT));
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Err(Fault::Carrier)
}

fn io_loop(
    mut end: Arc<Link>,
    socket: &str,
    commands: &Receiver<Command>,
    replies: &SyncSender<Reply>,
    control: &Mutex<Interrupt>,
) {
    let mut connected = true;
    while let Ok(command) = commands.recv() {
        let frames = match command {
            Command::Reconnect => {
                connected = reconnect(&mut end, socket, control);
                continue;
            }
            Command::Frames(frames) => frames,
        };
        let sent =
            if connected { sent(&end, &frames) } else { Err(Fault::Carrier) };
        if !answered(&end, &sent, frames.len(), replies) {
            return;
        }
    }
}

/// One reply for each of `frames`, up to the first failure. Whether anybody
/// still takes them.
fn answered(
    end: &Link,
    sent: &Result<(), Fault>,
    frames: usize,
    replies: &SyncSender<Reply>,
) -> bool {
    for _ in 0..frames {
        let reply = sent.clone().and_then(|()| received(end));
        let failed = reply.is_err();
        if replies.send(reply).is_err() {
            return false;
        }
        if failed {
            break;
        }
    }
    true
}

fn reconnect(
    end: &mut Arc<Link>,
    socket: &str,
    control: &Mutex<Interrupt>,
) -> bool {
    // A malformed reply can leave the old socket open. Release the
    // credential before asking the Server to resume that caller.
    let _ = link::shutdown(end);
    let Ok(link) = link::open(socket) else { return false };
    let mut interrupt =
        control.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if interrupt.stopped {
        return false;
    }
    *end = Arc::new(link);
    interrupt.link = end.clone();
    true
}

fn sent(link: &Link, frames: &[Vec<u8>]) -> Result<(), Fault> {
    let send = |bytes: &Vec<u8>| link::send(link, bytes, MAX_FRAME_BYTES);
    frames.iter().try_for_each(send).map_err(|error| match error {
        link::FrameError::Invalid => Fault::Kernel(Error::Invalid),
        link::FrameError::Host(_) => Fault::Carrier,
    })
}

fn received(link: &Link) -> Result<Vec<u8>, Fault> {
    link::recv(link, MAX_FRAME_BYTES).map_err(|error| match error {
        link::FrameError::Invalid => Fault::Wire,
        link::FrameError::Host(_) => Fault::Carrier,
    })
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
