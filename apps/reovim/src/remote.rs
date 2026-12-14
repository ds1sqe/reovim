//! A bounded socket worker; the Client's frame thread never performs IO.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use reovim_client::{Carrier, Client, Fault};
use reovim_host::clock;
use reovim_host::link::{self, Link};
use reovim_kernel_interface::{Error, Rd, wire::MAX_FRAME_BYTES};

use crate::Fail;

enum Command {
    Frame(Vec<u8>),
    Reconnect,
}

struct Interrupt {
    stopped: bool,
    link: Arc<Link>,
}

pub struct Remote {
    send: SyncSender<Command>,
    receive: Receiver<Result<Vec<u8>, Fault>>,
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
        match self.send.try_send(command) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(Error::Busy.into()),
            Err(TrySendError::Disconnected(_)) => Err(Fault::Carrier),
        }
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
        self.send
            .send(Command::Frame(bytes.to_vec()))
            .map_err(|_| Fault::Carrier)?;
        self.receive.recv().map_err(|_| Fault::Carrier)?
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.send.send(Command::Reconnect).map_err(|_| Fault::Carrier)
    }

    fn pause(&mut self) {
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn io_loop(
    mut end: Arc<Link>,
    socket: &str,
    commands: &Receiver<Command>,
    replies: &SyncSender<Result<Vec<u8>, Fault>>,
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
