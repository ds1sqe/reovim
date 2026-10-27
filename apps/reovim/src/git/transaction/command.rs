//! Blocking orchestration is confined to the admitted index worker.

use super::{Failure, failed};
use reovim_host::process::Service;
use reovim_kernel_interface::process::{self, Processes};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

pub fn run(
    service: &Service,
    cwd: &[u8],
    args: &[&[u8]],
    env: Vec<(Vec<u8>, Vec<u8>)>,
    input: &[u8],
    decision: &AtomicU8,
) -> Result<Vec<u8>, Failure> {
    let prefix: &[&[u8]] = &[
        b"--no-optional-locks",
        b"--no-replace-objects",
        b"--literal-pathspecs",
        b"-c",
        b"core.fsmonitor=false",
    ];
    let mut process = service
        .spawn(process::Request {
            program: "git".into(),
            cwd: cwd.to_vec(),
            env,
            args: prefix.iter().chain(args).map(|arg| arg.to_vec()).collect(),
            deadline_ms: 30000,
        })
        .map_err(mapped)?;
    let result = collect(&mut *process, input, decision);
    process.cancel();
    while process.wait() == process::Status::Running {
        std::thread::sleep(Duration::from_millis(1));
    }
    result
}

fn collect(
    process: &mut dyn process::Process,
    input: &[u8],
    decision: &AtomicU8,
) -> Result<Vec<u8>, Failure> {
    let mut sent = 0;
    let mut sealed = false;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut eof = [false; 2];
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if decision.load(Ordering::Acquire) == 2 || Instant::now() >= deadline {
            return Err(failed("Busy"));
        }
        sent += write(process, &input[sent..], &mut sealed)?;
        drain(process, process::Stream::Out, &mut out, &mut eof[0], 65536)?;
        drain(process, process::Stream::Err, &mut err, &mut eof[1], 4096)?;
        if let Some(result) = completed(process.wait(), eof, &err)? {
            return result.then_some(out).ok_or_else(|| Failure {
                name: "GitFailed".into(),
                detail: err,
            });
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn write(
    process: &mut dyn process::Process,
    input: &[u8],
    sealed: &mut bool,
) -> Result<usize, Failure> {
    if *sealed {
        return Ok(0);
    }
    if input.is_empty() {
        *sealed = match process.close_stdin() {
            Ok(sealed) => sealed,
            Err(process::Error::Gone) => true,
            Err(error) => return Err(mapped(error)),
        };
        return Ok(0);
    }
    let bytes = &input[..input.len().min(65536)];
    Ok(if process.write(bytes).map_err(mapped)? { bytes.len() } else { 0 })
}

fn drain(
    process: &mut dyn process::Process,
    stream: process::Stream,
    target: &mut Vec<u8>,
    eof: &mut bool,
    limit: usize,
) -> Result<(), Failure> {
    match process.read(stream, 65536).map_err(mapped)? {
        process::Read::Pending => (),
        process::Read::Eof => *eof = true,
        process::Read::Data(bytes) => {
            if target.len() + bytes.len() > limit {
                return Err(failed("NoSpace"));
            }
            target.extend(bytes);
        }
    }
    Ok(())
}

fn completed(
    status: process::Status,
    eof: [bool; 2],
    err: &[u8],
) -> Result<Option<bool>, Failure> {
    match status {
        process::Status::Exited(code) if eof == [true; 2] => {
            Ok(Some(code == 0))
        }
        process::Status::Failed(error) => Err(mapped(error)),
        process::Status::Signalled(_) => {
            Err(Failure { name: "GitFailed".into(), detail: err.to_vec() })
        }
        _ => Ok(None),
    }
}

fn mapped(error: process::Error) -> Failure {
    failed(match error {
        process::Error::NotFound => "Unavailable",
        process::Error::Denied => "Denied",
        process::Error::Invalid => "Invalid",
        process::Error::NoSpace => "NoSpace",
        process::Error::Unsupported => "Unsupported",
        process::Error::Gone => "Gone",
        process::Error::Cancelled | process::Error::TimedOut => "Busy",
        process::Error::Io => "Io",
    })
}
