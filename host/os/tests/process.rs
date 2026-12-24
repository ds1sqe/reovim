#![cfg(all(feature = "std", target_os = "linux"))]
//! Native process values, bounded streams and cancellation outcomes.

#[path = "../../../clients/rig/src/disk.rs"]
mod disk;

use std::time::{Duration, Instant};

use reovim_host::process::{Program, Service};
use reovim_kernel_interface::process::{
    Error, Process, Processes, Read, Request, Status, Stream,
};

fn service(deadline_ms: u64) -> Service {
    Service::new(
        "test.process",
        vec![Program {
            name: "shell".into(),
            executable: b"/bin/sh".to_vec(),
            directories: vec![b"/tmp".to_vec()],
            environment: vec![(b"PATH".to_vec(), b"/usr/bin:/bin".to_vec())],
            override_keys: vec![],
            capture_stdout: true,
            capture_stderr: true,
            deadline_ms,
        }],
        None,
    )
}

fn request(script: &[u8]) -> Request {
    Request {
        program: "shell".into(),
        args: vec![b"-c".to_vec(), script.to_vec()],
        cwd: b"/tmp".to_vec(),
        env: vec![],
        deadline_ms: 0,
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + disk::DISK_WAIT;
    while !ready() {
        assert!(Instant::now() < end, "process did not reach its outcome");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn terminal(process: &mut dyn Process) -> Status {
    let mut status = Status::Running;
    until(|| {
        status = process.wait();
        status != Status::Running
    });
    status
}

fn drain(process: &mut dyn Process, stream: Stream) -> Vec<u8> {
    let mut bytes = Vec::new();
    until(|| match process.read(stream, 65536).unwrap() {
        Read::Pending => false,
        Read::Data(data) => {
            bytes.extend(data);
            false
        }
        Read::Eof => true,
    });
    bytes
}

#[test]
fn stdin_stdout_stderr_exit_and_eof_are_distinct() {
    let mut process = service(3000)
        .spawn(request(b"cat; printf 'error' >&2; exit 7"))
        .unwrap();
    assert!(process.read(Stream::Out, 0).is_err());
    assert!(process.write(&vec![0; 65537]).is_err());
    until(|| process.write(b"bytes\x00\xff").unwrap());
    until(|| process.close_stdin().unwrap());
    assert_eq!(drain(&mut *process, Stream::Out), b"bytes\x00\xff");
    assert_eq!(drain(&mut *process, Stream::Err), b"error");
    assert_eq!(terminal(&mut *process), Status::Exited(7));
    assert_eq!(process.wait(), Status::Exited(7));
    // False is `not now`: the worker may still hold the lock.
    let mut late = Ok(false);
    until(|| {
        late = process.write(b"late");
        late != Ok(false)
    });
    assert_eq!(late, Err(Error::Gone));
}

#[test]
fn missing_grants_and_environment_are_denied() {
    let binding = service(3000);
    let mut denied = request(b"exit 0");
    denied.program = "ungranted".into();
    assert!(matches!(binding.spawn(denied), Err(Error::Denied)));
    let mut env = request(b"exit 0");
    env.env = vec![(b"LD_PRELOAD".to_vec(), b"untrusted".to_vec())];
    assert!(matches!(binding.spawn(env), Err(Error::Denied)));
    let mut cwd = request(b"exit 0");
    cwd.cwd = b"/".to_vec();
    let mut process = binding.spawn(cwd).unwrap();
    assert_eq!(terminal(&mut *process), Status::Failed(Error::Denied));
}

#[test]
fn full_output_does_not_prevent_cancellation_or_stdin_backpressure() {
    let mut process = service(0)
        .spawn(request(b"while :; do printf 'output'; done"))
        .unwrap();
    let bytes = vec![b'x'; 65536];
    until(|| !process.write(&bytes).unwrap());
    let mut first = Vec::new();
    until(|| {
        let len = u32::try_from(6 - first.len()).unwrap();
        if let Read::Data(bytes) = process.read(Stream::Out, len).unwrap() {
            first.extend(bytes);
        }
        first == b"output"
    });
    std::thread::sleep(Duration::from_millis(50));
    process.cancel();
    assert_eq!(terminal(&mut *process), Status::Failed(Error::Cancelled));
    let output = drain(&mut *process, Stream::Out);
    assert!(output.len() <= 65536, "stdout queue bound");
    assert!(
        output
            .iter()
            .zip(b"output".iter().cycle())
            .all(|(actual, expected)| actual == expected)
    );
}

#[test]
fn deadline_kills_a_never_exiting_process_and_signal_is_data() {
    let mut process =
        service(40).spawn(request(b"while :; do sleep 1; done")).unwrap();
    assert_eq!(terminal(&mut *process), Status::Failed(Error::TimedOut));
    let mut signalled = service(3000).spawn(request(b"kill -TERM $$")).unwrap();
    assert_eq!(terminal(&mut *signalled), Status::Signalled(15));
}

#[test]
fn dropping_an_observer_kills_and_reaps_its_live_child() {
    let mut process =
        service(0).spawn(request(b"printf '%s\n' $$; exec sleep 60")).unwrap();
    let mut identity = Vec::new();
    until(|| {
        if let Read::Data(bytes) = process.read(Stream::Out, 256).unwrap() {
            identity.extend(bytes);
        }
        identity.ends_with(b"\n")
    });
    let pid: u32 =
        std::str::from_utf8(&identity).unwrap().trim().parse().unwrap();
    let path = format!("/proc/{pid}");
    assert!(std::path::Path::new(&path).exists());
    drop(process);
    until(|| !std::path::Path::new(&path).exists());
}

fn available(
    process: &mut dyn Process,
    stream: Stream,
    output: &mut Vec<u8>,
) -> bool {
    match process.read(stream, 65536).unwrap() {
        Read::Pending => false,
        Read::Eof => true,
        Read::Data(bytes) => {
            output.extend(bytes);
            false
        }
    }
}

#[test]
fn simultaneous_output_streams_preserve_payloads_under_backpressure() {
    let mut process = service(3000)
        .spawn(request(
            b"head -c 131072 /dev/zero; head -c 131072 /dev/zero >&2",
        ))
        .unwrap();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    until(|| {
        let out_eof = available(&mut *process, Stream::Out, &mut out);
        let err_eof = available(&mut *process, Stream::Err, &mut err);
        out_eof && err_eof
    });
    assert_eq!(out, vec![0; 131_072]);
    assert_eq!(err, vec![0; 131_072]);
    assert_eq!(terminal(&mut *process), Status::Exited(0));
}

#[test]
fn argv_is_literal_and_environment_is_cleared_before_approved_overrides() {
    let mut literal = request(b"printf '%s' \"$1\"");
    literal.args.extend([b"arg0".to_vec(), b"$(printf injected)\xff".to_vec()]);
    let mut process = service(3000).spawn(literal).unwrap();
    assert_eq!(drain(&mut *process, Stream::Out), b"$(printf injected)\xff");
    assert_eq!(terminal(&mut *process), Status::Exited(0));
    let binding = Service::new(
        "test.environment",
        vec![Program {
            name: "env".into(),
            executable: b"/usr/bin/env".to_vec(),
            directories: vec![b"/tmp".to_vec()],
            environment: vec![(b"ALLOWED".to_vec(), b"old".to_vec())],
            override_keys: vec![b"ALLOWED".to_vec()],
            capture_stdout: true,
            capture_stderr: true,
            deadline_ms: 3000,
        }],
        None,
    );
    let mut args = request(b"");
    args.program = "env".into();
    args.args.clear();
    args.env = vec![(b"ALLOWED".to_vec(), b"new".to_vec())];
    let mut process = binding.spawn(args).unwrap();
    assert_eq!(drain(&mut *process, Stream::Out), b"ALLOWED=new\n");
    assert_eq!(terminal(&mut *process), Status::Exited(0));
    let mut invalid = request(b"exit 0");
    invalid.args.push(vec![0]);
    assert!(matches!(service(3000).spawn(invalid), Err(Error::Invalid)));
}

#[test]
fn exited_output_is_not_truncated_when_consumption_passes_the_deadline() {
    let mut process =
        service(200).spawn(request(b"head -c 65537 /dev/zero")).unwrap();
    assert_eq!(terminal(&mut *process), Status::Exited(0));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(drain(&mut *process, Stream::Out), vec![0; 65_537]);
    assert_eq!(process.wait(), Status::Exited(0));
}

struct Background(u32);

impl Drop for Background {
    fn drop(&mut self) {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", &self.0.to_string()])
            .status();
    }
}

#[test]
fn discarded_stderr_does_not_retain_a_daemonized_childs_stream() {
    let binding = Service::new(
        "test.clipboard",
        vec![Program {
            name: "daemon".into(),
            executable: b"/bin/sh".to_vec(),
            directories: vec![b"/tmp".to_vec()],
            environment: vec![(b"PATH".to_vec(), b"/usr/bin:/bin".to_vec())],
            override_keys: vec![],
            capture_stdout: true,
            capture_stderr: false,
            deadline_ms: 3000,
        }],
        None,
    );
    let mut args = request(b"sleep 300 >/dev/null & printf '%s' $!");
    args.program = "daemon".into();
    let mut process = binding.spawn(args).unwrap();
    let pid = drain(&mut *process, Stream::Out);
    let pid = std::str::from_utf8(&pid).unwrap().parse::<u32>().unwrap();
    let _background = Background(pid);
    // The child outlives this wait, so a stderr it held open would fail.
    assert!(drain(&mut *process, Stream::Err).is_empty());
    assert_eq!(terminal(&mut *process), Status::Exited(0));
    drop(process);
    assert!(
        std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "successful completion must preserve the daemon side effect"
    );
}

#[test]
fn host_exit_terminates_its_owned_child() {
    if std::env::var_os("REOVIM_PROCESS_PARENT_CHILD").is_some() {
        owned_child_helper();
    }
    let helper = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "host_exit_terminates_its_owned_child",
            "--nocapture",
        ])
        .env("REOVIM_PROCESS_PARENT_CHILD", "1")
        .output()
        .unwrap();
    assert!(helper.status.success(), "{helper:?}");
    let text = String::from_utf8(helper.stdout).unwrap();
    let pid = text
        .lines()
        .find_map(|line| line.strip_prefix("owned_pid="))
        .unwrap()
        .parse::<u32>()
        .unwrap();
    until(|| terminated(pid));
}

fn owned_child_helper() -> ! {
    use std::io::Write as _;
    let mut process =
        service(0).spawn(request(b"printf '%s\n' $$; exec sleep 60")).unwrap();
    let mut identity = Vec::new();
    until(|| {
        if let Read::Data(bytes) = process.read(Stream::Out, 64).unwrap() {
            identity.extend(bytes);
        }
        identity.ends_with(b"\n")
    });
    let pid = std::str::from_utf8(&identity).unwrap().trim();
    println!("\nowned_pid={pid}");
    std::io::stdout().flush().unwrap();
    // Bypass all observer destructors: the OS owner-death hook must act.
    std::process::exit(0);
}

fn terminated(pid: u32) -> bool {
    // A procfs file opened before exit can report ESRCH on read.
    const ESRCH: i32 = 3;
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(ESRCH) =>
        {
            true
        }
        Err(error) => panic!("child state: {error}"),
        Ok(stat) => {
            let state = stat.rsplit_once(") ").unwrap().1;
            state.starts_with('Z') || state.starts_with('X')
        }
    }
}
