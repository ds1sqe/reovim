//! Accepted Git owns its lifetime; bounds limit retained bytes, not draining.

use super::{Failure, Report};
use reovim_host::process::Service;
use reovim_kernel_interface::process::{self, Process, Processes};
use std::time::Duration;

struct Collected {
    output: Vec<u8>,
    detail: Vec<u8>,
    eof: [bool; 2],
    truncated: bool,
    io: bool,
    sealed: bool,
}

pub(super) fn run(
    service: &Service,
    cwd: &[u8],
    args: Vec<Vec<u8>>,
) -> Result<Report, Failure> {
    let mut prefix = vec![
        b"--no-optional-locks".to_vec(),
        b"--no-replace-objects".to_vec(),
        b"--literal-pathspecs".to_vec(),
        b"-c".to_vec(),
        b"core.fsmonitor=false".to_vec(),
    ];
    prefix.extend(args);
    let mut child = service
        .spawn(process::Request {
            program: "git".into(),
            args: prefix,
            cwd: cwd.to_vec(),
            env: Vec::new(),
            deadline_ms: 0,
        })
        .map_err(|error| Failure {
            name: format!("{error:?}"),
            detail: Vec::new(),
        })?;
    Ok(collect(&mut *child))
}

fn collect(child: &mut dyn Process) -> Report {
    let mut collected = Collected {
        output: Vec::new(),
        detail: Vec::new(),
        eof: [false; 2],
        truncated: false,
        io: false,
        sealed: false,
    };
    loop {
        collected.step(child);
        let status = child.wait();
        if status != process::Status::Running && collected.eof == [true; 2] {
            return collected.finish(status);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Collected {
    fn step(&mut self, child: &mut dyn Process) {
        if !self.sealed {
            self.seal(child);
        }
        self.drain(child, process::Stream::Out);
        self.drain(child, process::Stream::Err);
    }

    fn seal(&mut self, child: &mut dyn Process) {
        match child.close_stdin() {
            Ok(sealed) => self.sealed = sealed,
            Err(process::Error::Gone) => self.sealed = true,
            Err(_) => {
                self.io = true;
                self.sealed = true;
            }
        }
    }

    fn drain(&mut self, child: &mut dyn Process, stream: process::Stream) {
        let (bytes, index, limit) = match stream {
            process::Stream::Out => (&mut self.output, 0, 65536_usize),
            process::Stream::Err => (&mut self.detail, 1, 4096_usize),
        };
        match child.read(stream, 65536) {
            Ok(process::Read::Pending) => {}
            Ok(process::Read::Eof) => self.eof[index] = true,
            Ok(process::Read::Data(data)) => {
                let keep = data.len().min(limit.saturating_sub(bytes.len()));
                self.truncated |= keep != data.len();
                bytes.extend_from_slice(&data[..keep]);
            }
            Err(_) => {
                self.io = true;
                self.eof[index] = true;
            }
        }
    }

    fn finish(self, status: process::Status) -> Report {
        let error = match status {
            process::Status::Exited(0) if !self.io => "",
            process::Status::Exited(_) if !self.io => "GitFailed",
            _ => "Indeterminate",
        };
        Report {
            error: error.into(),
            detail: self.detail,
            output: self.output,
            truncated: self.truncated,
            blocked: None,
        }
    }
}
