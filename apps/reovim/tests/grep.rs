//! Directory argv grep through a real linked server and CLI process.
mod common;

use common::Server;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

fn grep(server: &Server, args: &[&str]) -> Output {
    common::app(&server.dir)
        .current_dir(&server.dir)
        .args(["cli", "--socket", &server.socket])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn directory_argv_and_explicit_fipe_command_share_rows_and_exit_codes() {
    let server = Server::start("directory-cli");
    server.file("a file", "한 needle needle\n".as_bytes());
    server.file("z", b"NEEDLE\n");
    let expected = "a file:1:5:한 needle needle\n\
                    a file:1:12:한 needle needle\nz:1:1:NEEDLE\n";
    for args in [
        vec!["grep", "needle", "/module/fs/root"],
        vec!["-c", "grep_dir \"needle\" /module/fs/root"],
    ] {
        let out = grep(&server, &args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
        assert_eq!(out.stderr, b"");
    }
    let files = grep(&server, &["grep", "-l", "needle", "/module/fs/root"]);
    assert_eq!(files.status.code(), Some(0));
    assert_eq!(files.stdout, b"a file\nz\n");
    let absent = grep(&server, &["grep", "absent", "/module/fs/root"]);
    assert_eq!(absent.status.code(), Some(1));
    assert_eq!(absent.stdout, b"");
    assert_eq!(absent.stderr, b"");
    let invalid = grep(&server, &["grep", "[", "/module/fs/root"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8(invalid.stderr).unwrap().contains("Invalid"));
}

#[test]
fn failures_keep_partial_stdout_and_report_skips_on_stderr() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start("directory-cli-errors");
    server.file("a", b"needle\0");
    server.file("b", b"needle\xff");
    server.file("c", b"needle\n");
    std::fs::set_permissions(
        server.dir.join("c"),
        std::fs::Permissions::from_mode(0o0),
    )
    .unwrap();
    server.file("d", b"needle\n");
    let out = grep(&server, &["grep", "needle", "/module/fs/root"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(out.stdout, b"d:1:1:needle\n");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("grep: a: skipped binary file\n"), "{err}");
    assert!(err.contains("grep: b: skipped invalid UTF-8 file\n"), "{err}");
    assert!(err.contains("grep: c: Denied\n"), "{err}");
}

#[test]
fn interrupt_after_first_row_cancels_the_live_walk() {
    use std::io::{BufRead as _, Read as _};
    let server = Server::start("directory-cli-cancel");
    server.file("a", &b"needle\n".repeat(60_000));
    let mut child = common::app(&server.dir)
        .current_dir(&server.dir)
        .args([
            "cli",
            "--socket",
            &server.socket,
            "grep",
            "needle",
            "/module/fs/root",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(output);
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        send.send(first).unwrap();
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail).unwrap();
    });
    let first =
        receive.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|error| {
            child.kill().unwrap();
            panic!("directory grep did not stream: {error}");
        });
    assert_eq!(first, "a:1:1:needle\n");
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let out = child.wait_with_output().unwrap();
    reader.join().unwrap();
    assert_eq!(out.status.code(), Some(130), "{out:?}");
    assert_eq!(out.stderr, b"");
    assert_eq!(server.sessions(1).len(), 1);
}

#[test]
fn relative_directory_uses_cli_cwd_and_refuses_paths_outside_server_grant() {
    let server = Server::start("directory-cli-cwd");
    std::fs::create_dir(server.dir.join("sub")).unwrap();
    server.file("root-file", b"needle\n");
    server.file("sub/inside", b"needle\n");
    let run = |directory: &str| {
        common::app(&server.dir)
            .current_dir(server.dir.join("sub"))
            .args(["cli", "--socket", &server.socket, "grep", "needle"])
            .arg(directory)
            .output()
            .unwrap()
    };
    let here = run(".");
    assert_eq!(here.status.code(), Some(0), "{here:?}");
    assert_eq!(here.stdout, b"inside:1:1:needle\n");
    let parent = run("..");
    assert_eq!(parent.status.code(), Some(0), "{parent:?}");
    assert_eq!(parent.stdout, b"root-file:1:1:needle\nsub/inside:1:1:needle\n");
    let subpath = run("../sub");
    assert_eq!(subpath.status.code(), Some(0), "{subpath:?}");
    assert_eq!(subpath.stdout, here.stdout);
    let outside = run("../..");
    assert_eq!(outside.status.code(), Some(2));
    assert_eq!(outside.stdout, b"");
    assert!(String::from_utf8(outside.stderr).unwrap().contains("Denied"));
    let absent = run("missing");
    assert_eq!(absent.status.code(), Some(2));
    assert!(String::from_utf8(absent.stderr).unwrap().contains("not found"));
}

#[test]
fn non_utf8_process_cwd_is_a_grep_error() {
    use std::os::unix::ffi::OsStringExt as _;
    let server = Server::start("directory-cli-non-utf8");
    let cwd = server.dir.join(std::ffi::OsString::from_vec(vec![255]));
    std::fs::create_dir(&cwd).unwrap();
    let out = common::app(&server.dir)
        .current_dir(cwd)
        .args(["cli", "--socket", &server.socket, "grep", "needle", "."])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(out.stdout, b"");
    assert!(String::from_utf8(out.stderr).unwrap().contains("unsupported"));
}
