//! Real porcelain and blob oracles, using the same granted Process table.

use crate::parse::{self, Status as Parsed};
use alloc::{format, vec, vec::Vec};
use reovim_host::process::{Program, Service};
use reovim_kernel_interface::process::{
    Processes, Read, Request, Status, Stream,
};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct Fixture(pub(super) PathBuf);

impl Fixture {
    pub(super) fn new(name: &str) -> Self {
        let root = std::env::temp_dir()
            .join(format!("reovim-git-oracle-{}-{name}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }

    pub(super) fn git(&self, args: &[&[u8]]) -> Vec<u8> {
        let root = self.0.as_os_str().as_bytes().to_vec();
        let program = Program {
            name: "git".into(),
            executable: b"/usr/bin/git".to_vec(),
            directories: vec![root.clone()],
            environment: vec![
                (b"GIT_CONFIG_NOSYSTEM".to_vec(), b"1".to_vec()),
                (b"GIT_CONFIG_GLOBAL".to_vec(), b"/dev/null".to_vec()),
            ],
            override_keys: Vec::new(),
            capture_stdout: true,
            capture_stderr: true,
            deadline_ms: 10000,
        };
        let service = Service::new("git.oracle", vec![program], None);
        let process = service
            .spawn(Request {
                program: "git".into(),
                args: args.iter().map(|arg| arg.to_vec()).collect(),
                cwd: root,
                env: Vec::new(),
                deadline_ms: 0,
            })
            .unwrap();
        collect(process)
    }
}

fn collect(
    mut process: alloc::boxed::Box<
        dyn reovim_kernel_interface::process::Process,
    >,
) -> Vec<u8> {
    let mut output = [Vec::new(), Vec::new()];
    let mut eof = [false; 2];
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let _ = process.close_stdin();
        drain(&mut *process, &mut output, &mut eof);
        if eof == [true; 2] && process.wait() != Status::Running {
            assert_eq!(process.wait(), Status::Exited(0), "{:?}", output[1]);
            return core::mem::take(&mut output[0]);
        }
        assert!(Instant::now() < end, "git oracle did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn drain(
    process: &mut dyn reovim_kernel_interface::process::Process,
    output: &mut [Vec<u8>; 2],
    eof: &mut [bool; 2],
) {
    for (i, stream) in [Stream::Out, Stream::Err].into_iter().enumerate() {
        match process.read(stream, 65536).unwrap() {
            Read::Data(bytes) => output[i].extend(bytes),
            Read::Eof => eof[i] = true,
            Read::Pending => {}
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn real_porcelain_and_index_keep_unborn_intent_and_native_names() {
    let fixture = Fixture::new("protocol");
    fixture.git(&[b"init", b"--initial-branch=main"]);
    std::fs::write(fixture.0.join("tracked"), b"old\n").unwrap();
    std::fs::write(fixture.0.join("intent"), b"new\n").unwrap();
    fixture.git(&[b"add", b"tracked"]);
    fixture.git(&[b"add", b"-N", b"intent"]);
    let native = b"raw-\xff\nname";
    let name = std::ffi::OsString::from_vec(native.to_vec());
    std::fs::write(fixture.0.join(name), b"native\n").unwrap();
    let raw = fixture.git(&[
        b"-c",
        b"core.fsmonitor=false",
        b"status",
        b"--porcelain=v2",
        b"-z",
        b"--branch",
        b"--untracked-files=all",
    ]);
    let mut status = Parsed::new();
    assert_eq!(raw.last(), Some(&0));
    for row in raw[..raw.len() - 1].split(|b| *b == 0) {
        status.record(row).unwrap();
    }
    status.finish().unwrap();
    assert_eq!(status.head.reference, b"refs/heads/main");
    assert_eq!(status.head.commit, parse::absent());
    let entry = &status.entries[native.as_slice()];
    assert_eq!(entry.path, native);
    assert_eq!((entry.index, entry.worktree), (b'?', b'?'));
    let entry = &status.entries[b"intent".as_slice()];
    assert_eq!((entry.index, entry.worktree), (b' ', b'A'));
    let raw = fixture.git(&[b"ls-files", b"--stage", b"-z", b"--", b"intent"]);
    let entry = parse::index(&raw[..raw.len() - 1], b"intent").unwrap();
    assert_eq!((entry.mode, entry.stage), (0o100_644, 0));
    let hex: Vec<u8> = entry
        .oid
        .bytes
        .iter()
        .flat_map(|byte| {
            let hex = b"0123456789abcdef";
            [hex[usize::from(byte >> 4)], hex[usize::from(byte & 15)]]
        })
        .collect();
    assert_eq!(fixture.git(&[b"cat-file", b"blob", &hex]), b"");
}
