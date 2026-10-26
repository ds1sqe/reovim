use alloc::vec::Vec;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{CAPACITY, Error, Program, Request, Shared, Status, native};

pub(super) fn run(shared: &Arc<Shared>, p: &Program, r: &Request) {
    if shared.cancelled.load(Ordering::Acquire) {
        shared.finish(Status::Failed(Error::Cancelled));
        return;
    }
    let deadline = deadline(p, r);
    let outcome =
        native::Native::spawn(p, r, shared, deadline).and_then(|mut child| {
            let outcome = drive(shared, &mut child, deadline);
            if outcome.is_err() {
                child.terminate();
            }
            outcome
        });
    shared.finish(outcome.unwrap_or_else(Status::Failed));
}

fn deadline(p: &Program, r: &Request) -> Option<Instant> {
    let ms = match (p.deadline_ms, r.deadline_ms) {
        (0, n) | (n, 0) => n,
        (a, b) => a.min(b),
    };
    (ms != 0)
        .then(|| Instant::now().checked_add(Duration::from_millis(ms)))
        .flatten()
}

fn drive(
    shared: &Shared,
    child: &mut native::Native,
    deadline: Option<Instant>,
) -> Result<Status, Error> {
    let mut input = Vec::new();
    let mut at = 0;
    let mut sealed = false;
    let mut status = Status::Running;
    loop {
        if shared.cancelled.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if status == Status::Running
            && deadline.is_some_and(|end| Instant::now() >= end)
        {
            return Err(Error::TimedOut);
        }
        feed(shared, child, &mut input, &mut at, &mut sealed)?;
        drain(shared, child, 0)?;
        drain(shared, child, 1)?;
        if let Some(done) = child.status()? {
            status = done;
        }
        let mut data = shared.data.lock().map_err(|_| Error::Io)?;
        if data.status != status {
            data.status = status;
            shared.notify();
        }
        let ended = status != Status::Running && data.eof == [true; 2];
        drop(data);
        if ended {
            return Ok(status);
        }
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

fn feed(
    shared: &Shared,
    child: &mut native::Native,
    input: &mut Vec<u8>,
    at: &mut usize,
    sealed: &mut bool,
) -> Result<(), Error> {
    if *sealed {
        return Ok(());
    }
    let mut data = shared.data.lock().map_err(|_| Error::Io)?;
    if *at == input.len() {
        input.clear();
        input.extend(data.input.drain(..));
        *at = 0;
        if !input.is_empty() {
            shared.notify();
        }
    }
    let seal = data.sealed && input.is_empty();
    drop(data);
    if seal {
        child.seal()?;
        *sealed = true;
    } else if *at < input.len() {
        *at += child.write(&input[*at..])?;
    }
    Ok(())
}

fn drain(
    shared: &Shared,
    child: &mut native::Native,
    stream: usize,
) -> Result<(), Error> {
    let data = shared.data.lock().map_err(|_| Error::Io)?;
    if data.eof[stream] {
        return Ok(());
    }
    let free = CAPACITY - data.output[stream].len();
    drop(data);
    let mut bytes = [0; 8192];
    let len = free.min(bytes.len());
    if len == 0 {
        return Ok(());
    }
    let Some(count) = child.read(stream, &mut bytes[..len])? else {
        return Ok(());
    };
    let mut data = shared.data.lock().map_err(|_| Error::Io)?;
    if count == 0 {
        data.eof[stream] = true;
    }
    data.output[stream].extend(&bytes[..count]);
    drop(data);
    shared.notify();
    Ok(())
}
