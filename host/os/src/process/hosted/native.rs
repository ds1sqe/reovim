#![allow(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use super::super::{Error, Program, Request};
use super::{Shared, spawner};
use reovim_kernel_interface::process::Status;
use std::sync::Arc;
use std::time::Instant;

pub(super) struct Native {
    child: Child,
    input: UnixStream,
    output: [Option<UnixStream>; 2],
}

impl Native {
    pub(super) fn spawn(
        p: &Program,
        r: &Request,
        shared: &Arc<Shared>,
        deadline: Option<Instant>,
    ) -> Result<Self, Error> {
        let cwd = PathBuf::from(OsString::from_vec(r.cwd.clone()));
        if !cwd.is_absolute() {
            return Err(Error::Denied);
        }
        let cwd = cwd.canonicalize().map_err(|error| mapped(&error))?;
        let allowed = p.directories.iter().any(|root| {
            PathBuf::from(OsString::from_vec(root.clone()))
                .canonicalize()
                .is_ok_and(|root| cwd.starts_with(root))
        });
        if !allowed {
            return Err(Error::Denied);
        }
        let (input, child_input) = pipe()?;
        let (out, child_out) = output(p.capture_stdout)?;
        let (err, child_err) = output(p.capture_stderr)?;
        let mut command =
            Command::new(OsString::from_vec(p.executable.clone()));
        command.env_clear().current_dir(cwd).process_group(0);
        for (key, value) in p.environment.iter().chain(&r.env) {
            super::valid_env(key, value)?;
            command.env(os(key), os(value));
        }
        command.args(r.args.iter().map(|arg| os(arg)));
        command.stdin(child_input).stdout(child_out).stderr(child_err);
        let child = spawner::spawn(command, shared, deadline)?;
        Ok(Self { child, input, output: [out, err] })
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> Result<usize, Error> {
        match self.input.write(bytes) {
            Ok(n) => Ok(n),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(0)
            }
            Err(e) => Err(mapped(&e)),
        }
    }

    pub(super) fn seal(&self) -> Result<(), Error> {
        self.input.shutdown(Shutdown::Write).map_err(|error| mapped(&error))
    }

    pub(super) fn read(
        &mut self,
        stream: usize,
        bytes: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        let Some(pipe) = self.output[stream].as_mut() else {
            return Ok(Some(0));
        };
        match pipe.read(bytes) {
            Ok(n) => Ok(Some(n)),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(mapped(&e)),
        }
    }

    pub(super) fn status(&mut self) -> Result<Option<Status>, Error> {
        Ok(self
            .child
            .try_wait()
            .map_err(|error| mapped(&error))?
            .map(exit_status))
    }

    pub(super) fn terminate(&mut self) {
        terminate(&mut self.child);
    }
}

pub(super) fn terminate(child: &mut Child) {
    // Keep the unreaped child as authority for its group id.
    let Ok(None) = child.try_wait() else { return };
    kill_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

fn output(capture: bool) -> Result<(Option<UnixStream>, Stdio), Error> {
    if !capture {
        return Ok((None, Stdio::null()));
    }
    let (owner, child) = pipe()?;
    Ok((Some(owner), child))
}

fn pipe() -> Result<(UnixStream, Stdio), Error> {
    let (owner, child) = UnixStream::pair().map_err(|error| mapped(&error))?;
    owner.set_nonblocking(true).map_err(|error| mapped(&error))?;
    Ok((owner, Stdio::from(OwnedFd::from(child))))
}

fn os(bytes: &[u8]) -> OsString {
    OsString::from_vec(bytes.to_vec())
}

fn mapped(error: &std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => Error::NotFound,
        std::io::ErrorKind::PermissionDenied => Error::Denied,
        _ => Error::Io,
    }
}

fn exit_status(status: std::process::ExitStatus) -> Status {
    status.code().map_or_else(
        || Status::Signalled(status.signal().unwrap_or(0).cast_unsigned()),
        |code| Status::Exited(i64::from(code)),
    )
}

fn kill_group(id: u32) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if let Ok(pid) = i32::try_from(id) {
        // SAFETY: the child owns this new process group; no pointers.
        unsafe {
            kill(-pid, 9);
        }
    }
}
