//! Separate index-write grant; native work never runs on the editor owner.

mod checkout;
mod command;
pub use checkout::Checkout;
mod native;

use reovim_git_api::index::{
    self, Failure, Request, Status, Transaction, Transactions,
};
use reovim_host::{process::Program, wake};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, AtomicUsize, Ordering},
};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub struct Index {
    pub root: Vec<u8>,
    pub program: Program,
    pub wake: Option<wake::Sender>,
}

struct Control {
    state: Mutex<Status>,
    decision: AtomicU8,
    wake: Option<wake::Sender>,
}

impl Control {
    fn publish(&self, state: Status) {
        *self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            state;
        if let Some(wake) = &self.wake {
            let _ = wake.notify();
        }
    }
}

struct Observer(Arc<Control>);

impl Transaction for Observer {
    fn poll(&mut self) -> Status {
        self.0.state.try_lock().map_or(Status::Pending, |state| state.clone())
    }

    fn commit(&mut self) -> Result<(), Failure> {
        if self.poll() != Status::Prepared {
            return Err(failed("Busy"));
        }
        self.0
            .decision
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| failed("Gone"))
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let _ = self.0.decision.compare_exchange(
            0,
            2,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

struct Admission;

impl Drop for Admission {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Transactions for Index {
    fn begin(&self, request: Request) -> Result<Box<dyn Transaction>, Failure> {
        validate(&request)?;
        admit()?;
        let admission = Admission;
        let control = Arc::new(Control {
            state: Mutex::new(Status::Pending),
            decision: AtomicU8::new(0),
            wake: self.wake.clone(),
        });
        let worker = control.clone();
        let program = self.program.clone();
        let root = self.root.clone();
        std::thread::Builder::new()
            .name("git-index".into())
            .spawn(move || {
                let _admission = admission;
                let result = native::stage(&request, &root, program, &worker);
                worker.publish(
                    result.map_or_else(Status::Failed, |()| Status::Committed),
                );
            })
            .map_err(|_| failed("NoSpace"))?;
        Ok(Box::new(Observer(control)))
    }
}

fn admit() -> Result<(), Failure> {
    for _ in 0..64 {
        let count = ACTIVE.load(Ordering::Acquire);
        if count >= 4 {
            return Err(failed("Busy"));
        }
        if ACTIVE
            .compare_exchange(
                count,
                count + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return Ok(());
        }
    }
    Err(failed("Busy"))
}

fn validate(request: &Request) -> Result<(), Failure> {
    if !request.cwd.starts_with(b"/") || request.cwd.contains(&0) {
        return Err(failed("Denied"));
    }
    let path = &request.path;
    if path.is_empty()
        || path.len() > 4096
        || path.contains(&0)
        || path
            .split(|&byte| byte == b'/')
            .any(|part| part.is_empty() || part == b"." || part == b"..")
    {
        return Err(failed("Invalid"));
    }
    if request.bytes.len() > 8 << 20 {
        return Err(failed("NoSpace"));
    }
    if let Some(entry) = &request.expected {
        validate_entry(entry)?;
    }
    Ok(())
}

fn validate_entry(entry: &index::Entry) -> Result<(), Failure> {
    if !matches!(entry.mode, 0o100_644 | 0o100_755)
        || !matches!(entry.oid.len(), 40 | 64)
        || !entry
            .oid
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    {
        return Err(failed("Invalid"));
    }
    Ok(())
}

fn failed(name: &str) -> Failure {
    Failure { name: name.into(), detail: Vec::new() }
}

#[cfg(test)]
mod tests;
