//! Directory grep through its typed command and process-shaped stream.
mod common;

use reovim_client::Host;
use reovim_kernel_interface::process::{Error as ProcessError, Status};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_rig::Rig;
use reovim_sdk::{
    command_stream::{self, Read, Stream},
    ops,
};
use std::rc::Rc;

struct Run {
    host: Rc<Host>,
    rd: Rd,
    h: Handle,
}

impl Run {
    fn begin(rig: &Rig, pattern: &str, files: bool) -> Self {
        rig.load("search", reovim_module_search::boot("")).unwrap();
        let host = common::host(rig);
        let result = common::line(
            &host.own(),
            &format!(
                "grep_dir {pattern:?} /module/fs/root{}",
                if files { " -files" } else { "" }
            ),
        );
        assert_eq!(result.tier, 0, "{result:?}");
        let rd = result.stream;
        assert_ne!(rd, Rd(0));
        let h = host.own().open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
        Self { host, rd, h }
    }

    fn read(&self, stream: Stream, len: u32) -> Result<Read, Error> {
        let ctx = self.host.own();
        let mut ctx: &dyn Calls = &ctx;
        command_stream::Call(&mut ctx, self.h)
            .read(command_stream::Request { stream, len })
    }

    fn status(&self) -> Status {
        let ctx = self.host.own();
        let mut ctx: &dyn Calls = &ctx;
        command_stream::Call(&mut ctx, self.h).wait().unwrap()
    }

    fn drain(&self, len: u32) -> (String, String, Status) {
        let mut pipes = [Vec::new(), Vec::new()];
        let mut eof = [false; 2];
        assert!(
            (0..100_000).any(|_| {
                self.turn(&mut pipes, &mut eof, len);
                eof == [true; 2]
            }),
            "stream did not finish"
        );
        let [out, err] = pipes;
        (
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
            self.status(),
        )
    }

    fn turn(&self, pipes: &mut [Vec<u8>; 2], eof: &mut [bool; 2], len: u32) {
        for (index, stream) in
            [Stream::Out, Stream::Err].into_iter().enumerate()
        {
            append(
                self.read(stream, len).unwrap(),
                &mut pipes[index],
                &mut eof[index],
                len,
            );
        }
    }
}

fn append(read: Read, bytes: &mut Vec<u8>, eof: &mut bool, len: u32) {
    match read {
        Read::Pending => {}
        Read::Data(chunk) => {
            assert!(chunk.len() <= len as usize);
            bytes.extend(chunk);
        }
        Read::Eof => *eof = true,
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        ops::close(&self.host.own(), self.h).unwrap();
    }
}

#[test]
fn rows_use_dfs_byte_order_smartcase_and_nested_ignore_policy() {
    let rig = Rig::new("directory-grep-order");
    rig.file(".gitignore", b"*.tmp\n");
    std::fs::create_dir_all(rig.dir().join("nested")).unwrap();
    rig.file("nested/.ignore", b"drop\n!keep.tmp\n");
    rig.file("nested/drop", b"needle\n");
    rig.file("nested/keep.tmp", b"needle\n");
    rig.file("a", "first\n한 needle needle\n".as_bytes());
    rig.file("z", b"NEEDLE\n");
    let run = Run::begin(&rig, "needle", false);
    assert_eq!(run.status(), Status::Running);
    let (out, err, status) = run.drain(13);
    assert_eq!(
        out,
        "a:2:5:한 needle needle\na:2:12:한 needle needle\n\
        nested/keep.tmp:1:1:needle\nz:1:1:NEEDLE\n"
    );
    assert_eq!(err, "");
    assert_eq!(status, Status::Exited(0));
    assert_eq!(run.status(), Status::Exited(0));
}

#[test]
fn skips_and_failures_stay_on_stderr_and_partial_errors_exit_two() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new("directory-grep-errors");
    rig.file("a", b"needle\0\n");
    rig.file("b", b"needle\n\xff");
    rig.file("c", b"needle\n");
    std::fs::set_permissions(
        rig.dir().join("c"),
        std::fs::Permissions::from_mode(0o0),
    )
    .unwrap();
    rig.file("d", b"ok needle\n");
    let run = Run::begin(&rig, "needle", false);
    let (out, err, status) = run.drain(65536);
    assert_eq!(out, "d:1:4:ok needle\n");
    assert!(err.contains("grep: a: skipped binary file\n"), "{err}");
    assert!(err.contains("grep: b: skipped invalid UTF-8 file\n"), "{err}");
    assert!(err.contains("grep: c: Denied\n"), "{err}");
    assert_eq!(status, Status::Exited(2));
}

#[test]
fn no_matches_exit_one_and_files_mode_emits_each_matching_file_once() {
    let rig = Rig::new("directory-grep-files");
    rig.file("a", b"needle needle\nneedle\n");
    rig.file("b", b"elsewhere\n");
    let run = Run::begin(&rig, "absent", false);
    assert_eq!(
        run.drain(65536),
        (String::new(), String::new(), Status::Exited(1))
    );
    drop(run);
    rig.unload("search").unwrap();
    let run = Run::begin(&rig, "needle", true);
    assert_eq!(
        run.drain(65536),
        ("a\n".into(), String::new(), Status::Exited(0))
    );
}

#[test]
fn cancelling_mid_walk_retires_search_and_retains_terminal_status() {
    let rig = Rig::new("directory-grep-cancel");
    rig.file("a", &b"needle\n".repeat(10_000));
    let run = Run::begin(&rig, "needle", false);
    let ctx = run.host.own();
    let mut ctx: &dyn Calls = &ctx;
    let progress = command_stream::Call(&mut ctx, run.h).progress().unwrap()[0];
    assert_eq!(run.read(Stream::Out, 0), Err(Error::Invalid));
    assert_eq!(run.read(Stream::Out, 65537), Err(Error::Invalid));
    assert_eq!(run.read(Stream::Out, 65536).unwrap(), Read::Pending);
    command_stream::Call(&mut ctx, run.h).cancel().unwrap();
    assert_eq!(run.status(), Status::Failed(ProcessError::Cancelled));
    command_stream::Call(&mut ctx, run.h).cancel().unwrap();
    assert_eq!(run.status(), Status::Failed(ProcessError::Cancelled));
    assert!(ops::info(ctx, progress).is_err());
    assert_eq!(run.read(Stream::Out, 1).unwrap(), Read::Eof);
    assert_eq!(run.read(Stream::Err, 1).unwrap(), Read::Eof);
    assert!(ops::info(ctx, run.rd).is_ok());
}

#[test]
fn long_lines_are_complete_across_bounded_chunks_and_reused_for_matches() {
    let rig = Rig::new("directory-grep-long");
    let line = format!("{}needle needle", "x".repeat(200_000));
    rig.file("a", format!("{line}\n").as_bytes());
    let run = Run::begin(&rig, "needle", false);
    let (out, err, status) = run.drain(4096);
    assert_eq!(out, format!("a:1:200001:{line}\na:1:200008:{line}\n"));
    assert_eq!(err, "");
    assert_eq!(status, Status::Exited(0));
}

#[test]
fn last_reader_close_cancels_and_raw_stdout_has_a_forward_frontier() {
    let rig = Rig::new("directory-grep-last-reader");
    rig.file("a", b"needle\nneedle\n");
    let run = Run::begin(&rig, "needle", false);
    let host = run.host.clone();
    let ctx = host.own();
    let second = ctx.open(run.rd, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let progress =
        command_stream::Call(&mut caller, run.h).progress().unwrap()[0];
    assert_eq!(
        command_stream::Call(&mut caller, second).cancel(),
        Err(Error::Denied)
    );
    let mut output = Vec::new();
    for _ in 0..1000 {
        match ops::read(&ctx, second, output.len() as u64, 7) {
            Ok(bytes) if bytes.is_empty() => break,
            Ok(bytes) => output.extend(bytes),
            Err(Error::Busy) => {}
            Err(error) => panic!("{error:?}"),
        }
    }
    assert_eq!(output, b"a:1:1:needle\na:2:1:needle\n");
    assert_eq!(ops::read(&ctx, second, 0, 1), Err(Error::Stale));
    let rd = run.rd;
    drop(run);
    assert!(ops::info(&ctx, progress).is_ok());
    ops::close(&ctx, second).unwrap();
    assert!(ops::info(&ctx, progress).is_err());
    assert!(ops::info(&ctx, rd).is_err());
}

#[test]
fn changed_source_is_reported_and_other_files_still_stream() {
    let rig = Rig::new("directory-grep-changed");
    rig.file("a", b"needle\nneedle\n");
    rig.file("b", b"needle\n");
    let run = Run::begin(&rig, "needle", false);
    let first = (0..1000)
        .find_map(|_| match run.read(Stream::Out, 65536).unwrap() {
            Read::Data(bytes) => Some(bytes),
            Read::Pending => None,
            Read::Eof => panic!("no first row"),
        })
        .unwrap();
    assert_eq!(first, b"a:1:1:needle\n");
    rig.file("a", b"changed source\n");
    let (out, err, status) = run.drain(65536);
    assert_eq!(out, "b:1:1:needle\n");
    assert!(err.contains("Stale"), "{err}");
    assert_eq!(status, Status::Exited(2));
}
