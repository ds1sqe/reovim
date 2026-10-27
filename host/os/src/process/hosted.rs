use alloc::boxed::Box;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use reovim_kernel_interface::process::{Read, Status, Stream};

use super::{Error, Process, Program, Request, Service};

mod native;
mod spawner;
mod worker;

const CAPACITY: usize = 65_536;
static OBSERVERS: AtomicUsize = AtomicUsize::new(0);

struct Admission;

fn admit() -> Result<Admission, Error> {
    for _ in 0..64 {
        let count = OBSERVERS.load(Ordering::Acquire);
        if count >= 64 {
            return Err(Error::NoSpace);
        }
        if OBSERVERS
            .compare_exchange(
                count,
                count + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return Ok(Admission);
        }
    }
    Err(Error::NoSpace)
}

impl Drop for Admission {
    fn drop(&mut self) {
        OBSERVERS.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Data {
    input: VecDeque<u8>,
    output: [VecDeque<u8>; 2],
    eof: [bool; 2],
    sealed: bool,
    status: Status,
    failure: Option<Error>,
}

struct Shared {
    data: Mutex<Data>,
    cancelled: AtomicBool,
    wake: Option<crate::wake::Sender>,
    _admitted: Admission,
}

impl Shared {
    fn notify(&self) {
        if let Some(wake) = &self.wake {
            let _ = wake.notify();
        }
    }

    fn finish(&self, status: Status) {
        let Ok(mut data) = self.data.lock() else {
            return;
        };
        if data.status == Status::Running {
            data.status = status;
        }
        if status == Status::Failed(Error::Io) {
            data.failure = Some(Error::Io);
        }
        data.input.clear();
        data.eof = [true; 2];
        drop(data);
        self.notify();
    }
}

fn try_data(shared: &Shared) -> Result<Option<MutexGuard<'_, Data>>, Error> {
    match shared.data.try_lock() {
        Ok(data) => Ok(Some(data)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Poisoned(_)) => Err(Error::Io),
    }
}

struct Observer {
    shared: Arc<Shared>,
    job: crate::job::Job<()>,
    status: Status,
}

pub(super) fn spawn(
    service: &Service,
    request: Request,
) -> Result<Box<dyn Process>, Error> {
    let program = service
        .programs
        .iter()
        .find(|p| p.name == request.program)
        .ok_or(Error::Denied)?;
    validate(&request, program)?;
    let program = program.clone();
    let shared = shared(service.wake.clone())?;
    let work = shared.clone();
    let job = crate::job::start(512 * 1024, move || {
        worker::run(&work, &program, &request);
    })
    .map_err(|_| Error::NoSpace)?;
    Ok(Box::new(Observer { shared, job, status: Status::Running }))
}

fn validate(request: &Request, program: &Program) -> Result<(), Error> {
    if request.program.is_empty()
        || request.program.len() > 1024
        || request.args.len() > 256
        || request.env.len() > 64
        || request.cwd.is_empty()
        || request.cwd.len() > 4096
        || request.cwd.contains(&0)
    {
        return Err(Error::Invalid);
    }
    let mut bytes = request.cwd.len();
    let lifetime = request.deadline_ms.max(program.deadline_ms);
    if std::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(lifetime))
        .is_none()
    {
        return Err(Error::Invalid);
    }
    validate_program(program)?;

    for arg in &request.args {
        if arg.len() > 4096 || arg.contains(&0) {
            return Err(Error::Invalid);
        }
        bytes = bytes.checked_add(arg.len()).ok_or(Error::Invalid)?;
    }
    for (key, value) in &request.env {
        valid_env(key, value)?;
        if !program.override_keys.contains(key) {
            return Err(Error::Denied);
        }
        bytes =
            bytes.checked_add(key.len() + value.len()).ok_or(Error::Invalid)?;
    }
    if bytes > CAPACITY {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate_program(program: &Program) -> Result<(), Error> {
    if program.executable.first() != Some(&b'/')
        || program.executable.len() > 4096
        || program.executable.contains(&0)
        || program.environment.len() > 64
        || program.directories.len() > 64
        || program.override_keys.len() > 64
    {
        return Err(Error::Invalid);
    }
    let mut bytes = program.executable.len();
    for path in &program.directories {
        if path.len() > 4096 || path.contains(&0) {
            return Err(Error::Invalid);
        }
        bytes += path.len();
    }
    for (key, value) in &program.environment {
        valid_env(key, value)?;
        bytes += key.len() + value.len();
    }
    for key in &program.override_keys {
        valid_env(key, &[])?;
        bytes += key.len();
    }
    if bytes > CAPACITY {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn valid_env(key: &[u8], value: &[u8]) -> Result<(), Error> {
    if key.is_empty()
        || key.len() > 255
        || key.contains(&0)
        || key.contains(&b'=')
        || value.len() > 4096
        || value.contains(&0)
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Process for Observer {
    fn write(&mut self, bytes: &[u8]) -> Result<bool, Error> {
        if bytes.len() > CAPACITY {
            return Err(Error::Invalid);
        }
        let Some(mut data) = try_data(&self.shared)? else {
            return Ok(false);
        };
        if data.sealed || data.status != Status::Running {
            return Err(Error::Gone);
        }
        if bytes.len() > CAPACITY - data.input.len() {
            return Ok(false);
        }
        data.input.extend(bytes);
        Ok(true)
    }

    fn close_stdin(&mut self) -> Result<bool, Error> {
        let Some(mut data) = try_data(&self.shared)? else {
            return Ok(false);
        };
        if data.status != Status::Running {
            return Err(Error::Gone);
        }
        data.sealed = true;
        Ok(true)
    }

    fn read(&mut self, stream: Stream, len: u32) -> Result<Read, Error> {
        if len == 0 || len as usize > CAPACITY {
            return Err(Error::Invalid);
        }
        let Some(mut data) = try_data(&self.shared)? else {
            return Ok(Read::Pending);
        };
        let at = usize::from(stream == Stream::Err);
        let count = (len as usize).min(data.output[at].len());
        if count != 0 {
            return Ok(Read::Data(data.output[at].drain(..count).collect()));
        }
        if data.eof[at] { Ok(Read::Eof) } else { Ok(Read::Pending) }
    }

    fn wait(&mut self) -> Status {
        self.status = match try_data(&self.shared) {
            Ok(Some(data)) => data.status,
            Ok(None) => return self.status,
            Err(error) => Status::Failed(error),
        };
        if self.status == Status::Running && self.job.poll().is_err() {
            self.status = Status::Failed(Error::Io);
        }
        self.status
    }

    fn cancel(&mut self) {
        if finished(&self.shared) {
            return;
        }
        self.shared.cancelled.store(true, Ordering::Release);
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn finished(shared: &Shared) -> bool {
    let Ok(Some(data)) = try_data(shared) else { return false };
    data.status != Status::Running && data.eof == [true; 2]
}

fn shared(wake: Option<crate::wake::Sender>) -> Result<Arc<Shared>, Error> {
    let admitted = admit()?;
    Ok(Arc::new(Shared {
        data: Mutex::new(Data {
            input: VecDeque::with_capacity(CAPACITY),
            output: core::array::from_fn(|_| VecDeque::with_capacity(CAPACITY)),
            eof: [false; 2],
            sealed: false,
            status: Status::Running,
            failure: None,
        }),
        cancelled: AtomicBool::new(false),
        wake,
        _admitted: admitted,
    }))
}
