//! The milestone slice through a real `reovim server` process: a
//! buffer over a file, written through `reovim cli`, saved to disk.

mod common;

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::Server;
use reovim_host::link;
use reovim_kernel_interface::wire::{Endpoint, MAX_FRAME_BYTES, Message};
use reovim_kernel_interface::{Op, Out, Rd, Reply};

#[test]
fn the_server_answers_a_raw_endpoint() {
    let server = Server::start("raw");
    let end = link::open(&server.socket).unwrap();
    let mut endpoint = Endpoint::default();
    let mut ask = |message: &Message| {
        let (_, bytes) = endpoint.send(message);
        link::send(&end, &bytes, MAX_FRAME_BYTES).unwrap();
        let (_, reply) = endpoint
            .receive(&link::recv(&end, MAX_FRAME_BYTES).unwrap())
            .unwrap();
        reply
    };
    let connect = Message::Connect { credential: Vec::new(), session: None };
    let Message::Reply(Reply::Ready(Ok(Out::Rds(ids)))) = ask(&connect) else {
        panic!("connect");
    };
    assert_eq!(ids.len(), 2);
    let mut rd = Rd(0);
    for name in ["module", "fs", "root"] {
        let op = Op::Lookup { rd, name: name.to_string() };
        let Message::Reply(Reply::Ready(Ok(Out::Rd(child)))) =
            ask(&Message::Request(op))
        else {
            panic!("lookup {name}");
        };
        rd = child;
    }
    let info = Message::Request(Op::Info { rd });
    let Message::Reply(Reply::Ready(Ok(Out::Info(info)))) = ask(&info) else {
        panic!("info");
    };
    assert_eq!(info.name.as_deref(), Some("root"));
}

#[test]
fn a_draft_reaches_disk_on_save_through_the_cli() {
    let server = Server::start("save");
    let original = server.file("note", b"first\n");
    server.file("second", b"second");
    let file = server.rd("/module/fs/root/note");
    server.line(&[
        "-c",
        concat!(
            "use text.open\n",
            "text.open.open (text.open.at /module/text/open) ",
            "(resource /module/fs/root/note)"
        ),
    ]);
    let buffer = server.rd(&format!("/module/text/{file}"));
    let target = format!("/module/text/{file}");

    // put writes the declared byte value into the same source-backed draft.
    let poured = ["cat", "/module/fs/root/second", "|", "put", &target];
    assert_eq!(server.line(&poured), "");
    assert_eq!(server.line(&["cat", &target]), "second");
    assert_eq!(server.disk("note"), original, "unchanged before save");
    let current = format!(
        concat!(
            "use text.history\n",
            "now = text.history.current (text.history.at \"{}\")\n",
            "[now.head, now.published]"
        ),
        target
    );
    assert_eq!(server.line(&["-c", &current]), "[2, 1]");
    assert_eq!(server.line(&["-c", &format!(
        "use text.publish\ntext.publish.save (text.publish.at \"{target}\")"
    )]), "");
    assert_eq!(server.disk("note"), b"second");
    assert_eq!(server.line(&["-c", &current]), "[2, 2]");
    assert_eq!(
        server.line(&[
            "-c",
            &format!(
                concat!(
                    "use text.history\n",
                    "tree = text.history.tree (text.history.at \"{}\")\n",
                    "[tree.head, tree.published]"
                ),
                target
            )
        ]),
        "[2, 2]"
    );

    // The children and the record through the cli, and the pointer
    // child.
    let listed = server.line(&["ls", "-a", "/module/text"]);
    assert!(listed.contains(&format!("{buffer} {file}")), "{listed}");
    let said = server.line(&["stat", &target]);
    assert!(said.starts_with("c rw  "), "{said}");
    assert!(said.contains("\ntext v1\n"), "{said}");
    // A Buffer is named by its source rd; `source` reads that rd raw.
    let pointer = format!("/module/text/{file}/source");
    let source = server.cli(&["cat", &pointer], b"").unwrap();
    let id = u64::from_le_bytes(source[..].try_into().unwrap());
    assert_eq!(id.to_string(), file);
}

#[test]
fn one_interactive_session_does_the_same() {
    let server = Server::start("interactive");
    server.file("note", b"first\n");
    server.file("third", b"third");
    let file = server.rd("/module/fs/root/note");
    // A session of lines keeps where it stands, so every target after
    // the `cd` is a name under it; the end of the input ends it, as it
    // ends sh.
    let script = format!(
        concat!(
            "use text.open\nuse text.publish\n",
            "cd /module/text\npwd\n",
            "opened = text.open.open (text.open.at /module/text/open) ",
            "(resource /module/fs/root/note)\n",
            "cat /module/fs/root/third | put /module/text/{0}\n",
            "cat /module/text/{0}\n",
            "missing_command\n",
            "text.publish.save (text.publish.at /module/text/{0})\n"
        ),
        file
    );
    let out = String::from_utf8(server.cli(&[], script.as_bytes()).unwrap());
    let out = out.unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[0], "/module/text");
    assert_eq!(lines[1], "third");
    assert_eq!(server.disk("note"), b"third");
}

#[test]
fn cd_above_a_link_is_where_a_shell_stands() {
    let server = Server::start("cd-link");
    for dir in ["here", "other/deep"] {
        std::fs::create_dir_all(server.dir.join(dir)).unwrap();
    }
    server.file("here/a", b"beside the link");
    server.file("other/a", b"above the directory");
    server.file("other/deep/a", b"in it");
    let link = server.dir.join("here/lo");
    std::os::unix::fs::symlink("../other/deep", link).unwrap();
    for cd in ["cd lo/..", "cd lo\ncd .."] {
        let script = format!("cd /module/fs/root/here\n{cd}\npwd\ncat a\n");
        let out = server.cli(&[], script.as_bytes()).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out, "/module/fs/root/other\nabove the directory", "{cd}");
    }
}

#[test]
fn the_version_and_the_usage_need_no_terminal_and_no_server() {
    let (dir, _) = common::place("version");
    let says = |args: &[&str]| {
        let output = common::app(&dir).args(args).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        (output.status.success(), text)
    };
    let version = concat!("reovim ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(says(&["--version"]), (true, version.into()));
    let (helped, usage) = says(&["--help"]);
    assert!(helped && usage.starts_with("usage: reovim server "), "{usage}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// `reovim cli` without a server: what a run could not do, and
/// `--help`, which needs no link at all.
#[test]
fn a_line_says_what_it_could_not_do_and_help_needs_no_server() {
    let server = Server::start("lines");
    let held = server.cli(&["cat", "/module/fs/root"], b"").unwrap_err();
    assert!(held.starts_with("reovim: /self/term: "), "{held}");
    assert!(held.contains("coreutils.cat: Unsupported"), "{held}");
    let nonsense = server.cli(&["nonsense"], b"").unwrap_err();
    assert!(nonsense.starts_with("reovim: /self/term:1:1: unknown name"));
    let entry = server.cli(&["-c", "help \"cat\""], b"").unwrap();
    assert_eq!(
        String::from_utf8(entry).unwrap(),
        concat!(
            "cat [-raw] [targets]            Read the files in order; ",
            "-raw keeps a typed cell's bytes.\n"
        )
    );

    // No link is opened for `--help`, which is the app's own usage and
    // no second spelling of the shell's `help`; a socket nobody listens
    // at is said with its path.
    let nowhere = server.dir.join("nowhere.sock");
    let nowhere = nowhere.to_str().unwrap();
    let cli = |args: &[&str]| {
        common::app(&server.dir)
            .args(["cli", "--socket", nowhere])
            .args(args)
            .output()
            .unwrap()
    };
    let helped = cli(&["--help"]);
    assert!(helped.status.success());
    let text = String::from_utf8(helped.stdout).unwrap();
    assert!(text.starts_with("usage: reovim server "), "{text}");
    assert!(
        text.contains(
            "reovim cli [--socket PATH] [--color[=WHEN]] [--help] [LINE...]"
        ),
        "{text}"
    );
    assert!(
        text.contains("help typed at it lists every name PATH holds"),
        "{text}"
    );
    assert!(
        text.contains("a directory as it was when the server first listed it"),
        "{text}"
    );
    let missing = cli(&["cat", "/"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(missing.stderr).unwrap(),
        format!("reovim: no server at {nowhere}\n")
    );
}

/// The Drivers under `/bin` come of Modules like any other: each loads
/// at `/module/<name>`, registers its own under the root's `bin`, and
/// `unload` refuses it as it refuses fs.
#[test]
fn the_drivers_under_bin_come_of_linked_modules() {
    let server = Server::start("bin");
    assert_eq!(
        server.line(&["ls", "/bin"]),
        concat!(
            "capture\ncapture_follow\ncat\ndate\ndmesg\n",
            "dmesg_follow\nfollow\ngrep\ngrep_dir\nkeys\nlog\nls\nstat\ntree\n",
            "uptime\nwatch"
        )
    );
    for name in ["coreutils", "sysutils"] {
        let rd = server.rd(&format!("/module/{name}"));
        assert!(rd.parse::<u64>().unwrap() > 0, "an rd: {rd}");
        let error =
            server.cli(&["-c", &format!("unload {name:?}")], b"").unwrap_err();
        assert!(error.contains("Denied"), "{error}");
    }

    for (name, api) in [("ls", "ls v1"), ("dmesg", "dmesg v2")] {
        let said = server.line(&["stat", &format!("/bin/{name}")]);
        assert!(said.contains(&format!("\n{api}\n")), "{said}");
        assert!(said.contains("  1 value("), "{said}");
        assert!(!said.contains("  0 run("), "{said}");
    }
}

#[test]
fn a_bad_typed_call_fails_before_anything_is_sent() {
    let server = Server::start("bad");
    let error = server
        .cli(
            &[
                "-c",
                concat!(
                    "use text.open\n",
                    "\"changed\" | put /module/fs/root/unchanged\n",
                    "text.open.new 1"
                ),
            ],
            b"",
        )
        .unwrap_err();
    assert!(error.contains("/self/term:"), "{error}");
    assert!(!server.dir.join("unchanged").exists());
    assert!(
        server
            .cli(&["call", "/module/fs/root", "create"], b"")
            .unwrap_err()
            .contains("unknown name")
    );
    assert!(
        server
            .cli(&["-c", "resource /missing"], b"")
            .unwrap_err()
            .contains("sdk.resource")
    );
    assert_eq!(server.line(&["-c", "\"new\" | put /module/fs/root/made"]), "");
    assert_eq!(server.disk("made"), b"new");
}

/// Every cli run makes a Session of its own and takes it away again:
/// after ten of them `/session` holds only the one the cli that asks
/// is in, and a watcher on `/session` sees a run arrive and leave.
#[test]
fn a_cli_run_takes_its_session_with_it() {
    let server = Server::start("sessions");
    for _ in 0..10 {
        assert_eq!(server.rd("/"), "0");
    }
    let listed = server.sessions(1);
    assert_eq!(listed.len(), 1, "ten runs left {listed:?}");
    assert!(listed[0].parse::<u64>().unwrap() > 0, "a Session: {listed:?}");

    // A watcher in a run of its own, which the listing shows once it
    // has connected; then one more run for it to watch.
    let watcher = common::app(&server.dir)
        .args(["cli", "--socket", &server.socket, "watch", "/session"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    assert_eq!(server.sessions(2).len(), 2, "the watcher never connected");
    let start = Instant::now();
    while server.line(&["cat", "/sys/info/watchers"]) == "0" {
        assert!(start.elapsed() < Duration::from_secs(2), "watch not ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    server.rd("/");
    std::thread::sleep(Duration::from_millis(200));
    let pid = watcher.id().to_string();
    // SIGINT is what Ctrl-C makes; the loop ends and exits 0.
    Command::new("kill").args(["-INT", &pid]).status().unwrap();
    let out = watcher.wait_with_output().unwrap();
    let seen = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{seen}");
    assert!(seen.contains(" Create "), "no Create: {seen}");
    assert!(seen.contains(" Delete "), "no Delete: {seen}");
}

#[test]
fn typed_lines_print_values_and_preserve_error_and_fault_tiers() {
    let server = Server::start("typed");
    let typed = |text: &str| {
        common::app(&server.dir)
            .args(["cli", "--socket", &server.socket, "-c", text])
            .output()
            .unwrap()
    };
    let value = typed("40 + 2");
    assert_eq!(value.status.code(), Some(0));
    assert_eq!(value.stdout, b"42\n");
    assert_eq!(value.stderr, b"");
    let error = typed("bad: Result<I64, String> = Err \"failed\"\nbad");
    assert_eq!(error.status.code(), Some(1));
    assert_eq!(error.stdout, b"");
    assert_eq!(error.stderr, b"reovim: failed\n");
    let bytes = typed("data: Vec<U8> = [0, 255, 120]\ndata");
    assert_eq!(bytes.status.code(), Some(0));
    assert_eq!(bytes.stdout, [0, 255, 120]);
    assert_eq!(bytes.stderr, b"");
    let fault = typed("use text.open\ntext.open.at /missing");
    assert_eq!(fault.status.code(), Some(2));
    assert_eq!(fault.stdout, b"");
    assert!(
        String::from_utf8(fault.stderr)
            .unwrap()
            .starts_with("reovim: /self/term: ")
    );
    let refused = typed("bad: I64 = True");
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        String::from_utf8(refused.stderr)
            .unwrap()
            .contains("reovim: /self/term:1:")
    );
    let write = typed("\"hello\" | put /module/fs/root/typed");
    assert_eq!(write.status.code(), Some(0), "{:?}", write.stderr);
    assert_eq!(server.disk("typed"), b"hello");
    let show = typed(concat!(
        "type Info: Show { name: String }\n",
        "Info { name: \"record\" } | put /module/fs/root/record"
    ));
    assert_eq!(show.status.code(), Some(0), "{:?}", show.stderr);
    assert_eq!(server.disk("record"), b"Info \"record\"");
}

#[test]
fn a_typed_stream_prints_and_cancels_on_sigint() {
    use std::io::BufRead;
    let server = Server::start("typed-stream");
    server.file("tail", b"ready\n");
    let mut watcher = common::app(&server.dir)
        .args([
            "cli",
            "--socket",
            &server.socket,
            "-c",
            "follow /module/fs/root/tail",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = watcher.stdout.take().unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut first = String::new();
        std::io::BufReader::new(output).read_line(&mut first).unwrap();
        sent.send(first).unwrap();
    });
    let first =
        received.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|error| {
            watcher.kill().unwrap();
            panic!("typed stream never printed its first bytes: {error}");
        });
    reader.join().unwrap();
    assert_eq!(first, "ready\n");
    let pid = watcher.id().to_string();
    Command::new("kill").args(["-INT", &pid]).status().unwrap();
    let stopped = watcher.wait_with_output().unwrap();
    assert!(stopped.status.success(), "{stopped:?}");
    assert!(stopped.stderr.is_empty(), "{stopped:?}");
}

#[test]
fn argv_boundaries_and_the_last_piped_line_own_the_exit_tier() {
    use std::io::Write as _;
    let server = Server::start("argv-boundaries");
    server.file("my file", b"spaced");
    server.file("quote\"file", b"quote");
    for (path, expected) in [
        ("/module/fs/root/my file", &b"spaced"[..]),
        ("/module/fs/root/quote\"file", &b"quote"[..]),
    ] {
        assert_eq!(server.cli(&["cat", path], b"").unwrap(), expected);
    }
    for name in [
        ":",
        "=",
        "$",
        "a|b",
        "back\\slash",
        "tab\tname",
        "line\nname",
        "हिन्दी",
        "ภาษาไทยที่",
        "e\u{301}",
        "👩\u{200d}💻",
        "zero\u{200b}width",
        "\u{feff}mark",
        "\u{202e}right",
        "\u{85}next",
        "esc\x1b[31m",
        "\x7f'${x}{y}",
    ] {
        server.file(name, name.as_bytes());
        let path = format!("/module/fs/root/{name}");
        let read = server.cli(&["cat", "-raw", &path], b"").unwrap();
        assert_eq!(read, name.as_bytes(), "{name:?}");
    }
    server.file("piped", b"");
    let source = "/module/fs/root/a|b";
    let target = "/module/fs/root/piped";
    server.cli(&["cat", source, "|", "put", target], b"").unwrap();
    assert_eq!(server.disk("piped"), b"a|b");
    assert_eq!(server.cli(&["'quoted'"], b"").unwrap(), b"'quoted'\n");
    for (script, tier, stdout) in [
        ("missing\n40 + 2\n", 0, &b"42\n"[..]),
        ("40 + 2\nmissing\n", 2, &b"42\n"[..]),
        ("bad: Result<I64, String> = Err \"failed\"\nbad\n", 1, &b""[..]),
    ] {
        let mut child = common::app(&server.dir)
            .args(["cli", "--socket", &server.socket])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(tier), "{result:?}");
        assert_eq!(result.stdout, stdout);
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert_eq!(stderr.matches("reovim:").count(), 1, "{stderr}");
    }
}

#[test]
fn presentation_strips_escapes_without_changing_pipeline_bytes() {
    let server = Server::start("presentation");
    let bytes = b"\x1b[7mhi\x1b[0m\n";
    server.file("painted", bytes);
    let path = "/module/fs/root/painted";
    assert_eq!(server.cli(&["cat", path], b"").unwrap(), b"hi\n");
    assert_eq!(
        server.cli(&["--color=always", "cat", path], b"").unwrap(),
        bytes
    );
    for color in ["--color=never", "--color=always"] {
        let out = server
            .cli(
                &[color, "cat", path, "|", "put", "/module/fs/root/copied"],
                b"",
            )
            .unwrap();
        assert_eq!(out, b"");
        assert_eq!(server.disk("copied"), bytes);
    }
}

#[test]
fn a_raw_file_keeps_every_byte() {
    let server = Server::start("raw-bytes");
    let painted = b"\x1b[31mred\x1b[0m\r\n\0end";
    server.file("painted", painted);
    let every: Vec<u8> = (0..=255).collect();
    server.file("every", &every);
    let of = |name: &str| format!("/module/fs/root/{name}");
    let raw = |line: &[&str]| server.cli(line, b"").unwrap();
    assert_eq!(raw(&["cat", "-raw", &of("painted")]), painted);
    assert_eq!(raw(&["cat", "-raw", &of("every")]), every);
    let line = format!("[\"{}\"] | cat -raw", of("painted"));
    assert_eq!(raw(&["-c", &line]), painted);
    let groups = [
        "(cat -raw \"{}\")",
        "(()\n([\"{}\"] | cat -raw))",
        "{ cat -raw \"{}\" }",
    ];
    for line in groups {
        let line = line.replace("{}", &of("painted"));
        assert_eq!(raw(&["-c", &line]), painted, "{line}");
    }
    let plain = raw(&["cat", &of("painted")]);
    assert_eq!(plain, b"red\r\n\0end");
    // Only the line that is raw keeps them.
    let line = format!("cat -raw \"{0}\"\ncat \"{0}\"", of("painted"));
    assert_eq!(raw(&["-c", &line]), [&painted[..], &plain].concat());
}

/// `reovim cli` with `args`, its input and output as given.
fn cli(server: &Server, args: &[&str]) -> Command {
    let mut command = common::app(&server.dir);
    command.args(["cli", "--socket", &server.socket]).args(args);
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    command
}

#[test]
fn a_write_that_fails_says_why_and_a_closed_pipe_nothing() {
    let server = Server::start("write-fails");
    let full = || std::fs::File::create("/dev/full").unwrap();
    for args in [&["help"][..], &["--help"], &["-c", "1"]] {
        let out = cli(&server, args).stdout(full()).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.contains("write error: No space left"), "{said}");
        assert!(!out.status.success(), "{args:?}");

        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = cli(&server, args).stdout(writer).output().unwrap();
        assert_eq!(out.status.code(), Some(141), "{args:?} {out:?}");
        assert_eq!(out.stderr, b"", "{args:?}");
    }
}

#[test]
fn piped_lines_go_on_after_one_that_is_not_utf8() {
    use std::io::Write as _;
    let server = Server::start("not-utf8");
    let mut child = cli(&server, &[]).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"1\n\xff\n40 + 2\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.stdout, b"1\n42\n");
    assert_eq!(out.stderr, b"reovim: the line is not UTF-8\n");
    assert!(out.status.success(), "{out:?}");

    // The reader of the output has gone: no line after it runs.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = cli(&server, &[]).stdout(writer).spawn().unwrap();
    let lines = b"1\n\"x\" | put /module/fs/root/after\n";
    child.stdin.take().unwrap().write_all(lines).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!((out.status.code(), &out.stderr[..]), (Some(141), &b""[..]));
    assert!(!server.dir.join("after").exists());
}

/// An editor on a link of its own that answers nothing it is asked, and
/// the path of its client directory.
fn silent_editor(server: &Server) -> (link::Link, String) {
    let end = link::open(&server.socket).unwrap();
    let mut endpoint = Endpoint::default();
    let mut ask = |message: &Message| {
        let (_, bytes) = endpoint.send(message);
        link::send(&end, &bytes, MAX_FRAME_BYTES).unwrap();
        let bytes = link::recv(&end, MAX_FRAME_BYTES).unwrap();
        match endpoint.receive(&bytes) {
            Some((_, Message::Reply(Reply::Ready(Ok(out))))) => out,
            other => panic!("{other:?}"),
        }
    };
    let credential = b"tui:9".to_vec();
    let Out::Rds(ids) = ask(&Message::Connect { credential, session: None })
    else {
        panic!("connect")
    };
    let mut name = |rd| match ask(&Message::Request(Op::Info { rd })) {
        Out::Info(info) => info.name.unwrap(),
        other => panic!("{other:?}"),
    };
    let home = format!("/session/{}/client/{}", name(ids[0]), name(ids[1]));
    (end, home)
}

/// The first shell of `server`, waiting for a line until its input is
/// dropped, and the path of its client directory.
fn waiting(server: &Server) -> (std::process::Child, String) {
    use std::io::{BufRead as _, BufReader, Write as _};
    let mut child = cli(server, &[]).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.as_mut().unwrap().write_all(b"ls /session\n").unwrap();
    let mut session = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut session)
        .unwrap();
    let clients = format!("/session/{}/client", session.trim());
    let client = server.line(&["ls", &clients]);
    (child, format!("{clients}/{client}"))
}

#[test]
fn a_shell_says_that_a_client_is_silent_or_its_link_down() {
    let server = Server::start("silent");
    let (mut shell, answers) = waiting(&server);
    let answers = format!("{answers}/self/fipe/budget");
    let (link, home) = silent_editor(&server);
    let id = home.rsplit('/').next().unwrap();
    assert_eq!(server.line(&["cat", &format!("{home}/role")]), "tui");
    let mode = format!("{home}/self/mode");
    let begun = Instant::now();
    let said = server.ran(&["cat", &mode]).unwrap_err();
    let busy =
        format!("coreutils.cat: Busy: client {id} gave no answer in 2 s");
    assert!(said.ends_with(&busy), "{said}");
    assert!(begun.elapsed() < Duration::from_secs(8), "{:?}", begun.elapsed());

    // Its path stands second, after a Client that answers.
    let cat =
        |paths: &[&str]| server.ran(&[&["cat"], paths].concat()).unwrap_err();
    let said = cat(&[&answers, &mode]);
    assert!(said.ends_with(&busy), "{said}");
    let said = cat(&[&mode, &answers]);
    assert!(said.ends_with(&busy), "{said}");

    link::close(link);
    // The server learns of a closed link on its own thread.
    let begun = Instant::now();
    while server.ran(&["ls", &home]).unwrap().contains("self") {
        assert!(begun.elapsed() < Duration::from_secs(10), "still up");
    }
    let down = format!("the link of client {id} is down");
    for path in [mode.clone(), format!("{home}/self")] {
        let said = server.ran(&["cat", &path]).unwrap_err();
        assert!(said.ends_with(&down), "{path}: {said}");
    }
    for paths in [[&answers, &mode], [&mode, &answers]] {
        let said = cat(&[paths[0], paths[1]]);
        assert!(said.ends_with(&down), "{paths:?}: {said}");
    }
    let said = cat(&[&answers, "/nosuch", &mode]);
    assert!(said.ends_with("/nosuch is missing"), "{said}");
    let from_there = format!("cd \"{home}\"\nls \"self/dev\"");
    let said = server.ran(&["-c", &from_there]).unwrap_err();
    assert!(said.ends_with(&down), "{said}");
    let other = server.ran(&["cat", &format!("{home}/nothing")]).unwrap_err();
    assert!(other.ends_with(&format!("{home}/nothing is missing")), "{other}");
    drop(shell.stdin.take());
    assert!(shell.wait().unwrap().success());
}

#[test]
fn a_shell_reads_its_own_role() {
    let server = Server::start("role");
    let mine = "/session/1/client/1/role";
    assert_eq!(server.line(&["cat", mine]), "cli");
}

#[test]
fn a_name_after_help_is_the_name() {
    let server = Server::start("help-names");
    for name in ["tree", "ls", "keys", "dmesg"] {
        let said = server.line(&["help", name]);
        assert!(said.starts_with(name), "{said}");
    }
    for name in ["nosuch", "inf"] {
        let wrong = server.ran(&["help", name]).unwrap_err();
        let said = format!("no command is named {name:?}");
        assert!(wrong.contains(&said), "{wrong}");
    }
    assert!(server.line(&["tree", "/", "1"]).contains("── module\n"));
}

#[test]
fn a_cli_that_waits_for_a_line_answers_for_its_tree() {
    let server = Server::start("waiting");
    let (mut waiting, home) = waiting(&server);
    let tree = server.line(&["ls", &format!("{home}/self")]);
    assert!(tree.lines().any(|name| name == "fipe"), "{tree}");
    drop(waiting.stdin.take());
    assert!(waiting.wait().unwrap().success());
}

/// The editor started in a directory that is gone by then. It has no
/// terminal here, so one that takes its names ends at that instead.
#[test]
fn a_deleted_working_directory_refuses_only_names_that_start_there() {
    let server = Server::start("work-gone");
    let gone = server.dir.join("gone");
    let there = server.dir.join("there");
    let attached = ["tui", "--socket", &server.socket];
    for role in [&[][..], &attached] {
        for (file, refused) in
            [("a", true), ("../a", true), (there.to_str().unwrap(), false)]
        {
            std::fs::create_dir(&gone).unwrap();
            let out = Command::new("sh")
                .args(["-c", "rmdir \"$PWD\" && exec \"$0\" \"$@\""])
                .arg(env!("CARGO_BIN_EXE_reovim"))
                .args(role)
                .arg(file)
                .current_dir(&gone)
                .env("HOME", &server.dir)
                .env("XDG_CONFIG_HOME", &server.dir)
                .env("XDG_DATA_HOME", &server.dir)
                .env("XDG_RUNTIME_DIR", &server.dir)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            let said = String::from_utf8(out.stderr).unwrap();
            let gone = format!("{file}: the working directory is gone");
            assert_eq!(said.contains(&gone), refused, "{role:?} {said}");
            assert!(!said.contains("NotFound"), "{role:?} {file} {said}");
            assert_eq!(out.status.code(), Some(1), "{role:?} {file}");
        }
    }
}
