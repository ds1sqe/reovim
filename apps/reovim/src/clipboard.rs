//! Clipboard assembly over the granted process table, never native waits.

use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use reovim_client::{Clip, Error, jobs::Work};
use reovim_host::{
    process::{Program, Service},
    wake,
};
use reovim_kernel_interface::process::{
    Error as ProcessError, Process, Processes, Read, Request, Status, Stream,
};

#[derive(Clone)]
struct Tool {
    name: String,
    args: Vec<Vec<u8>>,
}

pub fn clip(wake: Option<wake::Sender>) -> Clip {
    let environment = environment();
    let mut programs = Vec::new();
    let read = select(false, &environment, &mut programs);
    let write = select(true, &environment, &mut programs);
    let service = Service::new("client.clipboard", programs, wake);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let cwd = cwd.as_os_str().as_bytes().to_vec();
    Clip::background(Box::new(move |name, input| {
        if input.len() > 1 << 20 {
            return Err(Error::NoSpace);
        }
        let tool = match name {
            "clipboard.read" => &read,
            "clipboard.write" => &write,
            _ => return Err(Error::Unsupported),
        };
        let tool = tool.as_ref().ok_or(Error::Unsupported)?;
        let process = service
            .spawn(Request {
                program: tool.name.clone(),
                args: tool.args.clone(),
                cwd: cwd.clone(),
                env: Vec::new(),
                deadline_ms: 0,
            })
            .map_err(mapped)?;
        Ok(Box::new(Running {
            process,
            input,
            at: 0,
            sealed: false,
            output: Vec::new(),
            eof: [false; 2],
        }))
    }))
}

fn environment() -> Vec<(Vec<u8>, Vec<u8>)> {
    [
        "PATH",
        "HOME",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "LANG",
        "LC_ALL",
    ]
    .into_iter()
    .filter_map(|key| {
        std::env::var_os(key)
            .map(|value| (key.as_bytes().to_vec(), value.as_bytes().to_vec()))
    })
    .collect()
}

fn select(
    write: bool,
    environment: &[(Vec<u8>, Vec<u8>)],
    programs: &mut Vec<Program>,
) -> Option<Tool> {
    let tools: &[(&str, &[&str])] = if write {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("pbcopy", &[]),
        ]
    } else {
        &[
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
            ("pbpaste", &[]),
        ]
    };
    let (name, args, executable) = tools.iter().find_map(|(name, args)| {
        executable(name).map(|path| (*name, *args, path))
    })?;
    let direction = if write { "write" } else { "read" };
    let key = format!("{name}.{direction}");
    programs.push(Program {
        name: key.clone(),
        executable,
        directories: vec![b"/".to_vec()],
        environment: environment.to_vec(),
        override_keys: Vec::new(),
        capture_stdout: !write,
        capture_stderr: false,
        // A tool cut off early is a lost copy, and on a busy machine it can
        // need a second to start. Nobody waits for a copy, but for a paste.
        deadline_ms: if write { 10_000 } else { 3_000 },
    });
    Some(Tool {
        name: key,
        args: args.iter().map(|arg| arg.as_bytes().to_vec()).collect(),
    })
}

pub fn executable(name: &str) -> Option<Vec<u8>> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).find_map(|dir| {
        let path = dir.join(name);
        path.is_file()
            .then(|| path.canonicalize().ok())
            .flatten()
            .map(|path| path.as_os_str().as_bytes().to_vec())
    })
}

struct Running {
    process: Box<dyn Process>,
    input: Vec<u8>,
    at: usize,
    sealed: bool,
    output: Vec<u8>,
    eof: [bool; 2],
}

impl Work for Running {
    fn poll(&mut self) -> Option<Result<Vec<u8>, Error>> {
        match self.step() {
            Ok(false) => None,
            Ok(true) => Some(Ok(std::mem::take(&mut self.output))),
            Err(error) => {
                self.process.cancel();
                Some(Err(error))
            }
        }
    }
}

impl Running {
    fn step(&mut self) -> Result<bool, Error> {
        if !self.sealed {
            self.feed()?;
        }
        self.drain(Stream::Out)?;
        self.drain(Stream::Err)?;
        match self.process.wait() {
            Status::Running => Ok(false),
            Status::Exited(0) if self.at == self.input.len() => {
                Ok(self.eof == [true; 2])
            }
            Status::Failed(error) => Err(mapped(error)),
            Status::Exited(_) | Status::Signalled(_) => Err(Error::Busy),
        }
    }

    fn feed(&mut self) -> Result<(), Error> {
        if self.process.wait() != Status::Running {
            self.sealed = true;
            return Ok(());
        }
        if self.at < self.input.len() {
            return self.feed_chunk();
        }
        match self.process.close_stdin() {
            Ok(sealed) => self.sealed = sealed,
            Err(ProcessError::Gone)
                if self.process.wait() != Status::Running =>
            {
                self.sealed = true;
            }
            Err(error) => return Err(mapped(error)),
        }
        Ok(())
    }

    fn feed_chunk(&mut self) -> Result<(), Error> {
        let end = (self.at + 65536).min(self.input.len());
        if self.process.write(&self.input[self.at..end]).map_err(mapped)? {
            self.at = end;
        }
        Ok(())
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > (1 << 20) - self.output.len() {
            return Err(Error::NoSpace);
        }
        self.output.extend(bytes);
        Ok(())
    }

    fn drain(&mut self, stream: Stream) -> Result<(), Error> {
        match self.process.read(stream, 65536).map_err(mapped)? {
            Read::Eof => self.eof[usize::from(stream == Stream::Err)] = true,
            Read::Data(bytes) if stream == Stream::Out => {
                self.append(&bytes)?;
            }
            Read::Pending | Read::Data(_) => {}
        }
        Ok(())
    }
}

const fn mapped(error: ProcessError) -> Error {
    match error {
        ProcessError::Denied => Error::Denied,
        ProcessError::Invalid => Error::Invalid,
        ProcessError::NoSpace => Error::NoSpace,
        ProcessError::Unsupported | ProcessError::NotFound => {
            Error::Unsupported
        }
        ProcessError::Gone => Error::Gone,
        ProcessError::Cancelled => Error::Cancelled,
        ProcessError::Io | ProcessError::TimedOut => Error::Busy,
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn exited_tool_with_unsubmitted_input_is_not_a_success() {
    use std::time::{Duration, Instant};
    let service = Service::new(
        "test.clipboard",
        vec![Program {
            name: "true".into(),
            executable: b"/bin/true".to_vec(),
            directories: vec![b"/".to_vec()],
            environment: Vec::new(),
            override_keys: Vec::new(),
            capture_stdout: false,
            capture_stderr: false,
            deadline_ms: 1000,
        }],
        None,
    );
    let mut process = service
        .spawn(Request {
            program: "true".into(),
            args: Vec::new(),
            cwd: b"/".to_vec(),
            env: Vec::new(),
            deadline_ms: 0,
        })
        .unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while process.wait() == Status::Running {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut work = Running {
        process,
        input: b"not delivered".to_vec(),
        at: 0,
        sealed: false,
        output: Vec::new(),
        eof: [false; 2],
    };
    assert_eq!(work.poll(), Some(Err(Error::Busy)));
}
