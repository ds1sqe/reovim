use super::{Error, Job};
use std::sync::{Mutex, mpsc};

static RUNNING: Mutex<(usize, usize)> = Mutex::new((0, 0));
const JOBS: usize = 64;
const BYTES: usize = 64 * 1024 * 1024;

struct Admission(usize);

struct Completion<T> {
    sender: Option<mpsc::SyncSender<T>>,
    admission: Option<Admission>,
    wake: Option<crate::wake::Sender>,
}

impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        drop(self.admission.take());
        drop(self.sender.take());
        if let Some(wake) = &self.wake {
            let _ = wake.notify();
        }
    }
}

impl Admission {
    fn new(bytes: usize) -> Result<Self, Error> {
        let mut running = RUNNING.lock().map_err(|_| Error::Io)?;
        if running.0 >= JOBS || bytes > BYTES.saturating_sub(running.1) {
            return Err(Error::Busy);
        }
        running.0 += 1;
        running.1 += bytes;
        drop(running);
        Ok(Self(bytes))
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if let Ok(mut running) = RUNNING.lock() {
            running.0 -= 1;
            running.1 -= self.0;
        }
    }
}

pub(super) fn start<T: Send + 'static>(
    bytes: usize,
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<Job<T>, Error> {
    start_woken(bytes, None, run)
}

pub(super) fn start_woken<T: Send + 'static>(
    bytes: usize,
    wake: Option<crate::wake::Sender>,
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<Job<T>, Error> {
    let admitted = Admission::new(bytes)?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let completion =
        Completion { sender: Some(sender), admission: Some(admitted), wake };
    std::thread::Builder::new()
        .name("reovim-job".into())
        .spawn(move || {
            let mut completion = completion;
            let value = run();
            if let Some(sender) = completion.sender.take() {
                let _ = sender.send(value);
            }
        })
        .map_err(|error| unstarted(&error))?;
    Ok(Job { receiver })
}

/// A thread limit is met only while others run.
fn unstarted(error: &std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::WouldBlock => Error::Busy,
        kind => std::io::Error::from(kind).into(),
    }
}

#[cfg(test)]
mod tests;
