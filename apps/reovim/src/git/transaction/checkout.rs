//! Owned safe checkout shares admission with atomic index transactions.

mod owned;
mod paths;

use super::{Admission, admit, command, failed, native};
use reovim_git_api::checkout::{
    Failure, Report, Request, Status, Transaction, Transactions,
};
use reovim_host::{
    process::{Program, Service},
    wake,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

pub struct Checkout {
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

impl Transactions for Checkout {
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
            .name("git-checkout".into())
            .spawn(move || {
                let _admission = admission;
                let report = execute(&request, &root, program, &worker)
                    .unwrap_or_else(refused);
                worker.publish(Status::Finished(report));
            })
            .map_err(|_| failed("NoSpace"))?;
        Ok(Box::new(Observer(control)))
    }
}

fn validate(request: &Request) -> Result<(), Failure> {
    if !request.cwd.starts_with(b"/")
        || request.cwd.len() > 4096
        || request.cwd.contains(&0)
    {
        return Err(failed("Denied"));
    }
    let local = request.reference.starts_with(b"refs/heads/");
    let remote = request.reference.starts_with(b"refs/remotes/");
    if (!local && !remote)
        || request.reference.len() > 1024
        || request.reference.contains(&0)
        || !matches!(request.expected.len(), 40 | 64)
        || !request
            .expected
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(failed("Invalid"));
    }
    Ok(())
}

fn execute(
    request: &Request,
    root: &[u8],
    mut program: Program,
    control: &Control,
) -> Result<Report, Failure> {
    let service = Service::new(
        "module.git.checkout.prepare",
        vec![program.clone()],
        None,
    );
    native::directory(&request.cwd, root, &service, &control.decision)?;
    command::run(
        &service,
        &request.cwd,
        &[b"check-ref-format", &request.reference],
        Vec::new(),
        &[],
        &control.decision,
    )?;
    verify(request, &service, &control.decision)?;
    let candidates =
        paths::candidates(&service, &request.cwd, &control.decision)?;
    let args = arguments(request)?;
    control.publish(Status::Prepared);
    native::decision(&control.decision)?;
    control.publish(Status::Pending);
    verify(request, &service, &control.decision)?;
    // An accepted native checkout must outlive its observer and deadlines.
    program.deadline_ms = 0;
    let service =
        Service::new("module.git.checkout.owned", vec![program], None);
    let mut report = owned::run(&service, &request.cwd, args)?;
    if report.error == "GitFailed" {
        classify(&mut report, &candidates, &service, request, control);
    }
    Ok(report)
}

fn verify(
    request: &Request,
    service: &Service,
    decision: &AtomicU8,
) -> Result<(), Failure> {
    let reference = [&request.reference[..], b"^{commit}"].concat();
    let oid = command::run(
        service,
        &request.cwd,
        &[b"rev-parse", b"--verify", &reference],
        Vec::new(),
        &[],
        decision,
    )
    .map_err(stale_reference)?;
    if oid.strip_suffix(b"\n") != Some(request.expected.as_slice()) {
        return Err(failed("Stale"));
    }
    Ok(())
}

fn arguments(request: &Request) -> Result<Vec<Vec<u8>>, Failure> {
    if let Some(local) = request.reference.strip_prefix(b"refs/heads/") {
        if [b"HEAD".as_slice(), b"@", b"-"].contains(&local) {
            return Err(failed("Unsupported"));
        }
        return Ok(vec![
            b"checkout".to_vec(),
            b"--no-guess".to_vec(),
            b"--end-of-options".to_vec(),
            local.to_vec(),
            b"--".to_vec(),
        ]);
    }
    Ok(vec![
        b"checkout".to_vec(),
        b"--detach".to_vec(),
        request.expected.clone(),
        b"--".to_vec(),
    ])
}

fn refused(error: Failure) -> Report {
    Report {
        error: error.name,
        detail: error.detail,
        output: Vec::new(),
        truncated: false,
        blocked: None,
    }
}

fn classify(
    report: &mut Report,
    candidates: &std::collections::BTreeSet<Vec<u8>>,
    service: &Service,
    request: &Request,
    control: &Control,
) {
    if report
        .detail
        .windows(b"/index.lock': File exists".len())
        .any(|part| part == b"/index.lock': File exists")
    {
        report.error = "Busy".into();
        return;
    }
    if !paths::would_overwrite(&report.detail) {
        report.error = "Indeterminate".into();
        return;
    }
    report.error = "WouldOverwrite".into();
    let after = paths::candidates(service, &request.cwd, &control.decision);
    if after.as_ref().is_ok_and(|paths| paths == candidates) {
        report.blocked = paths::reconstruct(&report.detail, candidates);
    }
}

fn stale_reference(mut error: Failure) -> Failure {
    if error.name == "GitFailed" {
        error.name = "Stale".into();
    }
    error
}
