#![allow(unsafe_code)]
//! One lifetime-stable native parent, independent of requesting job threads.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{Error, Shared, native};

static SPAWNER: Mutex<Option<mpsc::SyncSender<Start>>> = Mutex::new(None);

struct Start {
    command: Command,
    shared: Arc<Shared>,
    deadline: Option<Instant>,
    reply: mpsc::SyncSender<Result<Spawned, Error>>,
}

struct Spawned(Option<Child>);

impl Spawned {
    fn take(mut self) -> Result<Child, Error> {
        self.0.take().ok_or(Error::Io)
    }
}

impl Drop for Spawned {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            native::terminate(child);
        }
    }
}

pub(super) fn spawn(
    command: Command,
    shared: &Arc<Shared>,
    deadline: Option<Instant>,
) -> Result<Child, Error> {
    let sender = sender()?;
    let (reply, receiver) = mpsc::sync_channel(1);
    sender
        .try_send(Start { command, shared: shared.clone(), deadline, reply })
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => Error::NoSpace,
            mpsc::TrySendError::Disconnected(_) => Error::Io,
        })?;
    loop {
        match receiver.try_recv() {
            Ok(result) => return result.and_then(Spawned::take),
            Err(mpsc::TryRecvError::Disconnected) => return Err(Error::Io),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        eligible(shared, deadline)?;
        std::thread::park_timeout(Duration::from_millis(2));
    }
}

fn sender() -> Result<mpsc::SyncSender<Start>, Error> {
    let mut slot = SPAWNER.lock().map_err(|_| Error::Io)?;
    if let Some(sender) = &*slot {
        return Ok(sender.clone());
    }
    let (sender, receiver) = mpsc::sync_channel(64);
    std::thread::Builder::new()
        .name("reovim-spawn".into())
        .spawn(move || serve(receiver))
        .map_err(|_| Error::NoSpace)?;
    *slot = Some(sender.clone());
    drop(slot);
    Ok(sender)
}

fn serve(receiver: mpsc::Receiver<Start>) {
    for mut start in receiver {
        let result = launch(&mut start);
        let _ = start.reply.send(result);
    }
}

fn launch(start: &mut Start) -> Result<Spawned, Error> {
    eligible(&start.shared, start.deadline)?;
    let parent = std::process::id();
    // SAFETY: the child hook only calls syscalls and constructs raw errors;
    // it never allocates, formats, locks or accesses inherited Rust state.
    unsafe {
        start.command.pre_exec(move || parent_death(parent));
    }
    start
        .command
        .spawn()
        .map(|child| Spawned(Some(child)))
        .map_err(|error| mapped(&error))
}

fn eligible(shared: &Shared, deadline: Option<Instant>) -> Result<(), Error> {
    if shared.cancelled.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    if deadline.is_some_and(|end| Instant::now() >= end) {
        return Err(Error::TimedOut);
    }
    Ok(())
}

fn parent_death(parent: u32) -> std::io::Result<()> {
    unsafe extern "C" {
        fn prctl(option: i32, ...) -> i32;
        fn getppid() -> i32;
    }
    const PR_SET_PDEATHSIG: i32 = 1;
    const SIGKILL: usize = 9;
    // SAFETY: Linux prctl's documented scalar arguments, with no pointers.
    let result =
        unsafe { prctl(PR_SET_PDEATHSIG, SIGKILL, 0_usize, 0_usize, 0_usize) };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: getppid takes no arguments and touches no Rust state.
    if unsafe { getppid() }.cast_unsigned() != parent {
        return Err(std::io::Error::from_raw_os_error(3));
    }
    Ok(())
}

fn mapped(error: &std::io::Error) -> Error {
    match error.kind() {
        std::io::ErrorKind::NotFound => Error::NotFound,
        std::io::ErrorKind::PermissionDenied => Error::Denied,
        _ => Error::Io,
    }
}

#[cfg(test)]
#[test]
fn transient_requester_exits_without_killing_its_child() {
    let requester = std::thread::spawn(|| {
        let shared = super::shared(None).unwrap();
        let mut command = Command::new("/bin/sleep");
        command
            .arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        spawn(command, &shared, None).unwrap()
    });
    let mut child = requester.join().unwrap();
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
}
