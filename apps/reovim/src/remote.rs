//! A Client over the link: one message out, the next message in; a
//! fresh link to the same socket when the old one is gone.

use reovim_client::{Carrier, Client, Fault};
use reovim_host::clock;
use reovim_host::link::{self, Link};
use reovim_kernel_interface::{Error, Rd, wire::MAX_FRAME_BYTES};

use crate::Fail;

pub struct Remote {
    link: Link,
    socket: String,
}

impl Remote {
    /// A Client on whoever listens at `socket`, connected as
    /// `credential`.
    pub fn client(
        socket: &str,
        credential: Vec<u8>,
        session: Option<Rd>,
    ) -> Result<Client, Fail> {
        let link = link::open(socket)?;
        let remote = Self { link, socket: socket.to_string() };
        Ok(Client::connect(Box::new(remote), credential, session, clock::now)?)
    }
}

impl Carrier for Remote {
    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        link::send(&self.link, bytes, MAX_FRAME_BYTES).map_err(framed)?;
        link::recv(&self.link, MAX_FRAME_BYTES).map_err(framed)
    }

    fn reconnect(&mut self) -> Result<(), Fault> {
        self.link = link::open(&self.socket).map_err(|_| Fault::Carrier)?;
        Ok(())
    }

    /// A millisecond: the answer is another process's to give, and an
    /// asker that spun would keep the editor it asks of from ever
    /// reaching the loop that would answer.
    fn pause(&mut self) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn framed(error: link::FrameError) -> Fault {
    match error {
        link::FrameError::Invalid => Error::Invalid.into(),
        link::FrameError::Host(_) => Fault::Carrier,
    }
}
