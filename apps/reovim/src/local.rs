//! A Client inside the server process: its messages go through a
//! `Connection` on this thread, no link. It loads through the same
//! `Files` the socket server loads through, so `load` from the cli
//! buffer of a bare `reovim FILE` reaches the ABI as it does over a
//! socket.

use std::cell::RefCell;
use std::rc::Rc;

use reovim_client::{Carrier, Client, Fault};
use reovim_host::clock;
use reovim_kernel_interface::Error;
use reovim_kernel_runtime::{Connection, Kernel};

use crate::server::{Files, Links};

pub struct Local {
    kernel: Rc<Kernel>,
    connection: Connection,
    files: Files,
    /// The server's links, when this Client shares a thread with them;
    /// `None` for one that waits on nobody.
    links: Option<Rc<RefCell<Links>>>,
    queued: Option<Vec<u8>>,
}

impl Local {
    /// A connected Client on `kernel`, whose waits serve `links`.
    pub fn client(
        kernel: &Rc<Kernel>,
        links: Option<&Rc<RefCell<Links>>>,
    ) -> Result<Client, Fault> {
        let kernel = kernel.clone();
        let links = links.cloned();
        let files = links
            .as_ref()
            .map_or_else(Files::default, |links| links.borrow().files());
        // Only the editor shares its thread with links; what waits on
        // nobody reads or writes the log.
        let role = if links.is_some() { "tui" } else { "log" };
        let local = Self {
            kernel: kernel.clone(),
            connection: Connection::new(),
            files,
            links,
            queued: None,
        };
        Client::connect(Box::new(local), Vec::new(), None, clock::now)
            .inspect(|client| kernel.role(client.cid(), role))
    }
}

impl Carrier for Local {
    fn send_owned(&mut self, bytes: Vec<u8>) -> Result<(), Fault> {
        if self.queued.is_some() {
            return Err(Error::Busy.into());
        }
        self.queued = Some(bytes);
        Ok(())
    }

    fn try_receive(&mut self) -> Result<Option<Vec<u8>>, Fault> {
        if self.kernel.poll_workers(1) != 0 {
            return Ok(None);
        }
        let Some(bytes) = self.queued.take() else { return Ok(None) };
        self.connection
            .handle(&self.kernel, &bytes, &mut self.files)
            .map(Some)
            .ok_or(Fault::Carrier)
    }

    fn exchange(&mut self, bytes: &[u8]) -> Result<Vec<u8>, Fault> {
        self.kernel.poll_workers(crate::server::REMOTE_BATCH);
        self.connection
            .handle(&self.kernel, bytes, &mut self.files)
            .ok_or(Fault::Carrier)
    }

    /// The other links served, never this Client's own: what this one
    /// waits on is another Client's to answer, and that Client's
    /// messages arrive on this thread. Without it the editor's own
    /// loop would never be reached again.
    fn pause(&mut self) {
        self.kernel.poll_workers(crate::server::REMOTE_BATCH);
        let Some(links) = &self.links else { return };
        if let Ok(mut links) = links.try_borrow_mut() {
            links.drain(&self.kernel);
        }
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
