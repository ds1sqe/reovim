//! A bounded socket worker; the Client's frame thread never performs IO.

use std::sync::mpsc::{
    self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError,
};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use reovim_client::{Carrier, Client, Fault};
use reovim_host::link::{self, Link};
use reovim_host::{clock, term};
use reovim_kernel_interface::{Error, Rd, wire::MAX_FRAME_BYTES};

use crate::Fail;

enum Command {
    Frame(Vec<u8>),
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
    interrupt: Arc<Mutex<Interrupt>>,
}

impl Remote {
    /// A Client on whoever listens at `socket`, connected as `credential`.
    pub fn client(
        socket: &str,
        credential: Vec<u8>,
        session: Option<Rd>,
    ) -> Result<Client, Fail> {
        let (remote, _) = Self::open(socket)?;
        Ok(Client::connect(Box::new(remote), credential, session, clock::now)?)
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
        Ok((Self { send, receive, interrupt }, worker))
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
        self.command(Command::Frame(bytes))
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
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
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(Error::Invalid.into());
        }
        self.blocking_send(Command::Frame(bytes.to_vec()))?;
        let tick = std::time::Duration::from_millis(20);
        wait_for_reply(|| self.receive.recv_timeout(tick))
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.blocking_send(Command::Reconnect)
    }

    fn pause(&mut self) {
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

// Each tick checks for a signal. Keep waiting for the same reply without
// putting a deadline on the exchange or sending the request again.
fn wait_for_reply(
    mut receive: impl FnMut() -> Result<Reply, RecvTimeoutError>,
) -> Reply {
    while !term::stopped() {
        match receive() {
            Ok(reply) => return reply,
            Err(RecvTimeoutError::Timeout) => (),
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
        let result = match command {
            Command::Reconnect => {
                connected = reconnect(&mut end, socket, control);
                continue;
            }
            Command::Frame(bytes) if connected => exchanged(&end, &bytes),
            Command::Frame(_) => Err(Fault::Carrier),
        };
        if replies.send(result).is_err() {
            return;
        }
    }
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

fn exchanged(link: &Link, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
    link::send(link, bytes, MAX_FRAME_BYTES).map_err(|error| match error {
        link::FrameError::Invalid => Fault::Kernel(Error::Invalid),
        link::FrameError::Host(_) => Fault::Carrier,
    })?;
    link::recv(link, MAX_FRAME_BYTES).map_err(|error| match error {
        link::FrameError::Invalid => Fault::Wire,
        link::FrameError::Host(_) => Fault::Carrier,
    })
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
