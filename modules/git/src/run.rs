//! Bounded process collection; neither child waits nor stderr can stall a poll.

use alloc::{boxed::Box, string::String, vec::Vec};
use reovim_kernel_interface::{
    Error,
    process::{self, Process, Processes},
};

use crate::memory::Held;

pub struct Failure {
    pub(super) name: String,
    pub(super) detail: Vec<u8>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self { name: alloc::format!("{error:?}"), detail: Vec::new() }
    }
}

pub struct Run {
    process: Box<dyn Process>,
    stream: usize,
    sealed: bool,
    input: Vec<u8>,
    sent: usize,
    pub(super) out: Vec<u8>,
    err: Vec<u8>,
    eof: [bool; 2],
    limit: usize,
    progressed: bool,
}

impl Run {
    pub(super) fn new(
        service: &dyn Processes,
        cwd: &[u8],
        ceiling: &[u8],
        args: Vec<Vec<u8>>,
        limit: usize,
    ) -> Result<Self, Failure> {
        let process = service
            .spawn(process::Request {
                program: "git".into(),
                args,
                cwd: cwd.to_vec(),
                env: alloc::vec![(
                    b"GIT_CEILING_DIRECTORIES".to_vec(),
                    ceiling.to_vec()
                )],
                deadline_ms: 0,
            })
            .map_err(mapped)?;
        Ok(Self {
            process,
            stream: 0,
            sealed: false,
            input: Vec::new(),
            sent: 0,
            out: Vec::new(),
            err: Vec::new(),
            eof: [false; 2],
            limit,
            progressed: true,
        })
    }

    pub(super) fn step(
        &mut self,
        held: &mut Held,
    ) -> Result<Option<i64>, Failure> {
        let before = self.position();
        let result = self.poll(held);
        self.progressed =
            before != self.position() || !matches!(result, Ok(None));
        result
    }

    pub(super) const fn progressed(&self) -> bool {
        self.progressed
    }

    const fn position(&self) -> (usize, bool, usize, usize, [bool; 2]) {
        (self.sent, self.sealed, self.out.len(), self.err.len(), self.eof)
    }

    fn poll(&mut self, held: &mut Held) -> Result<Option<i64>, Failure> {
        self.send()?;
        let stream = if self.stream == 0 {
            process::Stream::Out
        } else {
            process::Stream::Err
        };
        self.read(stream, held)?;
        self.stream ^= 1;
        let code = match self.process.wait() {
            process::Status::Running => return Ok(None),
            process::Status::Exited(code) => code,
            process::Status::Failed(error) => return Err(mapped(error)),
            process::Status::Signalled(_) => return Err(self.failed()),
        };
        if self.eof != [true; 2] {
            return Ok(None);
        }
        Ok(Some(code))
    }

    pub(super) fn input(&mut self, input: Vec<u8>) {
        self.input = input;
    }

    fn send(&mut self) -> Result<(), Failure> {
        if self.sent == self.input.len() {
            return self.seal();
        }
        let end = (self.sent + 16384).min(self.input.len());
        match self.process.write(&self.input[self.sent..end]) {
            Ok(true) => self.sent = end,
            Ok(false) => {}
            Err(process::Error::Gone) => self.sent = self.input.len(),
            Err(error) => return Err(mapped(error)),
        }
        Ok(())
    }

    fn seal(&mut self) -> Result<(), Failure> {
        if !self.sealed {
            self.sealed = match self.process.close_stdin() {
                Ok(sealed) => sealed,
                Err(process::Error::Gone) => true,
                Err(error) => return Err(mapped(error)),
            };
        }
        Ok(())
    }

    fn read(
        &mut self,
        stream: process::Stream,
        held: &mut Held,
    ) -> Result<(), Failure> {
        let (target, limit, eof) = match stream {
            process::Stream::Out => (&mut self.out, self.limit, 0),
            process::Stream::Err => (&mut self.err, 4096, 1),
        };
        match self.process.read(stream, 65536).map_err(mapped)? {
            process::Read::Pending => {}
            process::Read::Eof => self.eof[eof] = true,
            process::Read::Data(bytes) => {
                append(target, bytes, limit, held)?;
            }
        }
        Ok(())
    }

    pub(super) fn failed(&self) -> Failure {
        Failure { name: "GitFailed".into(), detail: self.err.clone() }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.process.cancel();
    }
}

fn mapped(error: process::Error) -> Failure {
    let name = match error {
        process::Error::NotFound => "Unavailable",
        process::Error::Denied => "Denied",
        process::Error::Invalid => "Invalid",
        process::Error::NoSpace => "NoSpace",
        process::Error::Unsupported => "Unsupported",
        process::Error::Gone => "Gone",
        process::Error::Cancelled | process::Error::TimedOut => "Busy",
        process::Error::Io => "Io",
    };
    Failure { name: name.into(), detail: Vec::new() }
}

fn append(
    target: &mut Vec<u8>,
    bytes: Vec<u8>,
    limit: usize,
    held: &mut Held,
) -> Result<(), Failure> {
    if target.len().saturating_add(bytes.len()) > limit {
        return Err(Error::NoSpace.into());
    }
    held.vector(target, bytes.len())?;
    target.extend(bytes);
    Ok(())
}
