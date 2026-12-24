//! `server --log PATH`: every `/sys/log` entry appended to a file as
//! one text line. The Kernel keeps its ring; this is a consumer's copy,
//! read by a caller without a session.

use std::rc::Rc;

use reovim_host::fs;
use reovim_kernel_interface::{Error, Handle, Op, Out, Rights};
use reovim_kernel_runtime::Kernel;
use reovim_sdk::log;

use crate::Fail;
use crate::own::Own;

/// How much of the log one read asks for.
const CHUNK: u32 = 65536;

pub struct Sink {
    own: Own<Rc<Kernel>>,
    h: Handle,
    /// The first sequence not yet in the file.
    next: u64,
    path: String,
}

impl Sink {
    /// A reader of `/sys/log` on `kernel`; `path` made if missing.
    pub fn open(kernel: &Rc<Kernel>, path: &str) -> Result<Self, Fail> {
        let mut own = Own::new(kernel.clone());
        let h = own.open("log", Rights::READ)?;
        match fs::create(path) {
            Ok(()) | Err(reovim_host::Error::Exists) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Self { own, h, next: 1, path: path.to_string() })
    }

    /// Append what arrived since the last step. Reading the log writes
    /// nothing to it.
    pub fn step(&mut self) -> Result<(), Fail> {
        while self.append()? {}
        Ok(())
    }

    /// Append what one read holds; false once nothing is left.
    fn append(&mut self) -> Result<bool, Fail> {
        let entries = self.read()?;
        let Some(last) = entries.last() else { return Ok(false) };
        // The ring moved past us: say so, then go on from what is kept.
        let mut text = match entries[0].seq {
            first if first > self.next => format!("# trimmed to {first}\n"),
            _ => String::new(),
        };
        text.extend(entries.iter().map(log::Entry::line));
        let at = fs::stat(&self.path)?.len;
        fs::write(&self.path, at, text.as_bytes())?;
        self.next = last.seq + 1;
        Ok(true)
    }

    /// Whole entries from `next` on, as many as one read holds.
    fn read(&mut self) -> Result<Vec<log::Entry>, Error> {
        let (h, at) = (self.h, self.next);
        match self.own.step(Op::Read { h, at, len: CHUNK })? {
            Out::Bytes(bytes) => Ok(log::parse(&bytes)),
            _ => Err(Error::Invalid),
        }
    }
}
