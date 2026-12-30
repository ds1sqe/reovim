//! Native PTY admission uses the same gate as the application loop.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use reovim_client::{Calls, Host, Rights};
use reovim_client_api::{Key, draft};
use reovim_client_tui::{Step, Tui};
use reovim_host::term;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};
use reovim_sdk::{decode, ops};
use reovim_text_api::history;

pub const CHILD: &str = "REOVIM_HISTORY_PTY_CHILD";
pub const SOCKET: &str = "REOVIM_HISTORY_PTY_SOCKET";
pub const ARTIFACTS: &str = "REOVIM_HISTORY_PTY_ARTIFACTS";
const TEST: &str = concat!(
    "tui::history_tests::",
    "terminal_backpressure_keeps_fifteen_hundred_keys"
);
const PASTE_TEST: &str =
    "tui::history_tests::an_idle_editor_receives_a_complete_eight_kib_paste";
const PARTIAL_TEST: &str = concat!(
    "tui::history_tests::",
    "a_partial_unicode_scalar_does_not_wait_for_its_remaining_bytes"
);

// Only the child of this test records the input chosen by drive and
// the actual terminal wait at each transition between files and work.
struct RemoteInput {
    stream: UnixStream,
    last: Option<(reovim_kernel_interface::Rd, bool)>,
    early_key: bool,
    /// Whether background work ran in this turn.
    worked: bool,
}

thread_local! {
    static REMOTE: std::cell::RefCell<Option<RemoteInput>> =
        const { std::cell::RefCell::new(None) };
}

/// Every turn ends here, one that waited for a key or not.
pub(super) fn turn_ends() {
    worked(false);
}

/// Not called in a turn that skips the work, as a request is on its way.
pub(super) fn background_worked() {
    worked(true);
}

fn worked(now: bool) {
    REMOTE.with_borrow_mut(|observer| {
        if let Some(record) = observer {
            record.worked = now;
        }
    });
}

pub(super) fn before_background(event: Option<&term::Event>) {
    if event != Some(&term::Event::Key(term::Key::Char('j'))) {
        return;
    }
    REMOTE.with_borrow_mut(|observer| {
        if let Some(record) = observer {
            record.early_key |= !record.worked;
        }
    });
}

pub(super) fn input_wait(tui: &Tui, returning: bool, wait: u64) {
    REMOTE.with_borrow_mut(|observer| {
        let Some(record) = observer else { return };
        // Until the work ran Git has not seen what is on show.
        if !record.worked {
            return;
        }
        let Some(draft) = tui.over() else { return };
        let state = (draft, returning);
        if record.last.replace(state) != Some(state) {
            record.stream.write_all(&[u8::try_from(wait).unwrap()]).unwrap();
        }
    });
}

#[test]
fn remote_input_takes_a_key_before_background_work() {
    if std::env::var_os(CHILD).is_some() {
        remote_key();
        return;
    }
    let session = Session(format!("reovim-remote-key-{}", std::process::id()));
    let artifacts = std::env::temp_dir().join(&session.0);
    std::fs::create_dir(&artifacts).unwrap();
    let init = Command::new("git")
        .current_dir(&artifacts)
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::write(artifacts.join("note"), b"remote note\na\nb\n").unwrap();
    std::fs::write(artifacts.join("other"), b"second file\n").unwrap();
    let socket = artifacts.join("input.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    launch(
        &session,
        &socket,
        &artifacts,
        "tui::history_tests::remote_input_takes_a_key_before_background_work",
    );
    session.run(&[
        "set-window-option",
        "-t",
        "history",
        "remain-on-exit",
        "on",
    ]);
    let mut control = accept(&listener);
    control.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut read = || {
        let mut byte = [0];
        control.read_exact(&mut byte).expect("remote input stalled");
        byte[0]
    };
    assert_eq!(read(), 20, "first file");
    // The waiting poll can take the first key. The next key must
    // arrive at the start of its turn, before any Git work. The edit makes
    // the return compare at once: signs of an unchanged text are kept until
    // the next comparison is due, up to a second later.
    session.run(&["send-keys", "-t", "history", "jjjx:e other", "Enter"]);
    assert_eq!(read(), 20, "other file");
    session.run(&["send-keys", "-t", "history", "C-^"]);
    assert_eq!(read(), 1, "returning comparison");
    assert_eq!(read(), 20, "finished comparison");
    session.run(&["send-keys", "-t", "history", ":qa!", "Enter"]);
    assert_eq!(read(), b'j', "remote callback missed the queued j");
    assert!(exit_code(&artifacts, Duration::from_secs(5)).is_some());
    std::fs::remove_dir_all(artifacts).unwrap();
}

fn remote_key() {
    let stream =
        UnixStream::connect(std::env::var_os(SOCKET).unwrap()).unwrap();
    let record =
        RemoteInput { stream, last: None, early_key: false, worked: false };
    REMOTE.replace(Some(record));
    let root = std::env::var(ARTIFACTS).unwrap();
    let address = format!("{root}/server.sock");
    // The server is not in the process of the test: that one stands still
    // while tmux runs, and is slow beside the other tests.
    let socket = address.clone();
    std::thread::spawn(move || {
        crate::server::run(&socket, &root, None, &[])
            .unwrap_or_else(|error| panic!("{error}"));
    });
    let end = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(&address).is_err() {
        assert!(Instant::now() < end, "server did not start");
        std::thread::yield_now();
    }
    let code = super::remote(&address, None, &["note".into()])
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(code, 0);
    let mut record = REMOTE.take().unwrap();
    let answer = if record.early_key { b'j' } else { b'!' };
    record.stream.write_all(&[answer]).unwrap();
}

#[test]
fn a_partial_unicode_scalar_does_not_wait_for_its_remaining_bytes() {
    if std::env::var_os(CHILD).is_some() {
        partial_child();
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2"
    ));
    let artifacts = root.join("partial-input-pty");
    std::fs::create_dir_all(&artifacts).unwrap();
    let socket = root.join(format!("partial-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = Session(format!("reovim-partial-{}", std::process::id()));
    launch(&session, &socket, &artifacts, PARTIAL_TEST);
    let mut control = accept(&listener);
    control.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    marker(&mut control, b'B');
    session.run(&["send-keys", "-t", "history", "-H", "e2"]);
    control.write_all(b"R").unwrap();
    let blocked = partial_probe(&mut control, &session);
    marker(&mut control, b'U');
    assert!(!blocked, "terminal poll waited for the held Unicode suffix");
    std::fs::remove_file(socket).unwrap();
}

fn partial_probe(control: &mut UnixStream, session: &Session) -> bool {
    let mut byte = [0];
    let blocked = match control.read_exact(&mut byte) {
        Ok(()) => {
            assert_eq!(byte, [b'D']);
            false
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            true
        }
        other => panic!("partial probe: {other:?}"),
    };
    session.run(&["send-keys", "-t", "history", "-H", "82", "ac"]);
    if blocked {
        marker(control, b'E');
    }
    blocked
}

fn partial_child() {
    let mut control =
        UnixStream::connect(std::env::var_os(SOCKET).unwrap()).unwrap();
    term::enter().unwrap();
    control.write_all(b"B").unwrap();
    marker(&mut control, b'R');
    let mut complete = false;
    for _ in 0..8 {
        if let Some(term::Event::Key(key)) =
            super::terminal_input(true, 1, None).unwrap()
        {
            assert_eq!(key, term::Key::Char('€'));
            complete = true;
        }
    }
    control.write_all(if complete { b"E" } else { b"D" }).unwrap();
    finish_scalar(complete);
    for _ in 0..8 {
        assert!(super::terminal_input(true, 1, None).unwrap().is_none());
    }
    term::leave().unwrap();
    control.write_all(b"U").unwrap();
}

fn finish_scalar(complete: bool) {
    if complete {
        return;
    }
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        assert!(
            Instant::now() < end,
            "complete Unicode scalar was not delivered"
        );
        if let Some(term::Event::Key(key)) =
            super::terminal_input(true, 1, None).unwrap()
        {
            assert_eq!(key, term::Key::Char('€'));
            break;
        }
    }
}

#[test]
fn an_idle_editor_receives_a_complete_eight_kib_paste() {
    // Keys typed in such numbers are the case of
    // `terminal_backpressure_keeps_fifteen_hundred_keys`.
    if std::env::var_os(CHILD).is_some() {
        paste_child();
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2"
    ));
    let artifacts = root.join("idle-paste-pty");
    std::fs::create_dir_all(&artifacts).unwrap();
    let socket = root.join(format!("paste-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = Session(format!("reovim-paste-{}", std::process::id()));
    launch(&session, &socket, &artifacts, PASTE_TEST);
    let mut control = accept(&listener);
    control.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    marker(&mut control, b'B');
    session.run(&["resize-window", "-t", "history", "-x", "100", "-y", "30"]);
    marker(&mut control, b'Z');
    session.run(&["send-keys", "-t", "history", "i"]);
    session.run(&["set-buffer", &"p".repeat(8192)]);
    // As a person's terminal does it, with marks around the text.
    session.run(&["paste-buffer", "-p", "-t", "history"]);
    session.run(&["send-keys", "-t", "history", "Escape"]);
    marker(&mut control, b'D');
    std::fs::remove_file(socket).unwrap();
}

fn paste_child() {
    let mut control =
        UnixStream::connect(std::env::var_os(SOCKET).unwrap()).unwrap();
    term::enter().unwrap();
    term::capture(true).unwrap();
    let mut app = editor_rig("idle-paste-pty-child");
    assert!(super::terminal_input(true, 0, None).unwrap().is_none());
    control.write_all(b"B").unwrap();
    idle_resize();
    control.write_all(b"Z").unwrap();
    let mut admitted = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    let mut pastes = 0;
    while admitted.last() != Some(&Key::Esc) {
        assert!(Instant::now() < end, "paste stalled after {admitted:?}");
        let event = super::terminal_input(true, 1, None).unwrap();
        if let Some(term::Event::Paste(paste)) = &event {
            pastes += 1;
            super::paste_step(&mut app.tui, paste, &app.editor)
                .unwrap_or_else(|error| panic!("{error}"));
        } else {
            key(&mut app.tui, &mut admitted, event.as_ref());
        }
    }
    assert_eq!((pastes, admitted.len()), (1, 2), "one event for all of it");
    let expected = format!("{}before\n", "p".repeat(8192));
    assert_eq!(source(&app).0, expected.as_bytes());
    term::leave().unwrap();
    control.write_all(b"D").unwrap();
}

fn idle_resize() {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < end, "idle resize was not delivered");
        if matches!(
            super::terminal_input(true, 1, None).unwrap(),
            Some(term::Event::Resize)
        ) {
            assert_eq!(term::size().unwrap(), (100, 30));
            return;
        }
    }
}

#[test]
fn terminal_backpressure_keeps_fifteen_hundred_keys() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }
    let root = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tmp/tcx/08-t2"
    ));
    let artifacts = root.join("history-pty");
    std::fs::create_dir_all(&artifacts).unwrap();
    let socket = root.join(format!("history-{}.sock", std::process::id()));
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = Session(format!("reovim-history-{}", std::process::id()));
    launch(&session, &socket, &artifacts, TEST);
    let mut control = accept(&listener);
    control.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    marker(&mut control, b'B');
    let payload = payload();
    session.run(&["send-keys", "-t", "history", "-l", "--", &payload]);
    marker(&mut control, b'C');
    let output = session.output(&["capture-pane", "-p", "-t", "history"]);
    std::fs::write(artifacts.join("paused-screen.txt"), &output).unwrap();
    assert!(String::from_utf8_lossy(&output).contains("1024 queued"));
    control.write_all(b"R").unwrap();
    marker(&mut control, b'D');
    std::fs::remove_file(socket).unwrap();
}

pub struct Session(pub String);

impl Session {
    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        command.args(["-L", &self.0]);
        command
    }
    pub fn run(&self, args: &[&str]) {
        let output = self.command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "tmux: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    pub fn output(&self, args: &[&str]) -> Vec<u8> {
        let output = self.command().args(args).output().unwrap();
        assert!(output.status.success(), "tmux capture failed");
        output.stdout
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").status();
    }
}

/// The exit code of a launched child, once its shell has written it. A tmux
/// that misses the end of its child never tells the code.
pub fn exit_code(artifacts: &Path, limit: Duration) -> Option<String> {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        let code = std::fs::read_to_string(artifacts.join("exit"));
        if let Some(code) = code.ok().filter(|code| code.ends_with('\n')) {
            return Some(code.trim().into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

pub fn launch(session: &Session, socket: &Path, artifacts: &Path, test: &str) {
    let executable = std::env::current_exe().unwrap();
    let stderr = artifacts.join("child-errors.log");
    // An earlier run may have left its code in the same directory.
    let _ = std::fs::remove_file(artifacts.join("exit"));
    let script = format!(
        concat!(
            "exec /bin/bash -c '\"$REOVIM_HISTORY_EXE\" ",
            "--exact {} --nocapture 2>\"$REOVIM_HISTORY_ERRORS\"; ",
            "echo $? >\"${}/exit\"'"
        ),
        test, ARTIFACTS
    );
    let output = session
        .command()
        .args([
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "history",
            "-x",
            "80",
            "-y",
            "24",
        ])
        .args([
            "-e",
            &format!("{CHILD}=1"),
            "-e",
            &format!("{SOCKET}={}", socket.display()),
            "-e",
            &format!("{ARTIFACTS}={}", artifacts.display()),
            "-e",
            &format!("REOVIM_HISTORY_EXE={}", executable.display()),
            "-e",
            &format!("REOVIM_HISTORY_ERRORS={}", stderr.display()),
            "-e",
            "RUST_BACKTRACE=1",
        ])
        .arg(script)
        .env_remove("NO_COLOR")
        .env("SHELL", "/bin/bash")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "tmux: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let log = artifacts.join("terminal.log");
    let quote = log.to_str().unwrap().replace('\'', "'\\''");
    session.run(&["pipe-pane", "-t", "history", &format!("cat > '{quote}'")]);
}

pub fn accept(listener: &UnixListener) -> UnixStream {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        match listener.accept() {
            Ok((stream, _)) => return stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("control accept: {error}"),
        }
        assert!(Instant::now() < end, "PTY child did not connect");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn marker(control: &mut UnixStream, expected: u8) {
    let mut byte = [0];
    control.read_exact(&mut byte).unwrap();
    assert_eq!(byte, [expected]);
}

fn payload() -> String {
    let mut text = String::from("0i");
    text.extend(
        (0..1497).map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap())),
    );
    text.push('\x1b');
    text
}

pub struct EditorRig {
    pub rig: Rig,
    pub host: Rc<Host>,
    pub editor: Rc<Editor>,
    pub tui: Tui,
}

pub fn editor_rig(name: &str) -> EditorRig {
    let rig = Rig::new(name);
    rig.file("file", b"before\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let used = editor.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), used.booted())));
    let mut tui =
        opened(&host, table, rig.clipping(), "", Some("file"), None).unwrap();
    tui.frame(80, 24).unwrap();
    EditorRig { rig, host, editor, tui }
}

fn pending_quit(name: &str) -> EditorRig {
    let mut app = editor_rig(name);
    let _frame = app.host.wire().frame_scope();
    app.rig.hold_flush(true);
    typed(&mut app.tui, "A after<Esc>");
    for _ in 0..8 {
        app.host.poll_owned();
    }
    assert_eq!(typed(&mut app.tui, "ZQ"), Step::Quit(0));
    app
}

struct BrokenLink;

impl reovim_client::Carrier for BrokenLink {
    fn exchange(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<u8>, reovim_client::Fault> {
        use reovim_kernel_interface::wire::{self, Message};
        use reovim_kernel_interface::{Out, Rd, Reply};
        let (seq, message) = wire::decode(bytes).unwrap();
        if !matches!(message, Message::Connect { .. }) {
            return Ok(Vec::new());
        }
        let connected = Out::Rds(vec![Rd(1), Rd(2)]);
        Ok(wire::encode(seq, &Message::Reply(Reply::ok(connected))))
    }
}

#[test]
fn forced_exit_reports_once_after_restoring_the_terminal() {
    let app = pending_quit("pending-quit-log");
    let log = Rig::new("quit-log");
    let host = log.host();
    let warnings = || {
        reovim_client::log::tail(log.client().tree(), 1)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.level_name() == "warn")
            .map(|entry| entry.bytes)
            .collect::<Vec<_>>()
    };
    let mut terminal = Vec::new();
    let mut restored = false;
    let leave = || {
        assert_eq!(warnings(), Vec::<Vec<u8>>::new());
        restored = true;
        Ok(())
    };
    let warned = super::finish_terminal(
        &host,
        &app.editor,
        None,
        Ok(0),
        leave,
        &mut terminal,
    );
    assert!(matches!(warned, Ok(0)));
    assert!(restored);
    assert_eq!(terminal, b"");
    let expected = b"Changes to \"file\" may remain on the server";
    assert_eq!(warnings(), [expected]);
    let clean = super::finish_terminal(
        &host,
        &Editor::new(),
        None,
        Ok(1),
        || Ok(()),
        &mut terminal,
    );
    assert!(matches!(clean, Ok(1)));
    assert_eq!(warnings(), [expected]);
    assert_eq!(terminal, b"");
}

#[test]
fn forced_exit_warning_cannot_hide_a_broken_reply() {
    use reovim_host::clock;
    let app = pending_quit("pending-quit-broken");
    let client = reovim_client::Client::connect(
        Box::new(BrokenLink),
        Vec::new(),
        None,
        clock::now,
    )
    .unwrap();
    let host = Host::over(client, clock::monotonic);
    assert!(host.wire().resolve("/sys/log").is_err());
    assert!(host.wire().server_lost());
    let mut terminal = Vec::new();
    let result = super::finish_terminal(
        &host,
        &app.editor,
        None,
        Ok(0),
        || Ok(()),
        &mut terminal,
    );
    assert_eq!(
        terminal,
        b"reovim: Changes to \"file\" may remain on the server\n"
    );
    assert!(matches!(
        result, Err(crate::Fail::Typed(1, ref line))
        if line == "Lookup: invalid server reply, link gone"
    ));
}

fn child() {
    let mut control =
        UnixStream::connect(std::env::var_os(SOCKET).unwrap()).unwrap();
    control.set_nonblocking(true).unwrap();
    let artifacts = PathBuf::from(std::env::var_os(ARTIFACTS).unwrap());
    term::enter().unwrap();
    let mut app = editor_rig("history-pty-child");
    let host = app.host.clone();
    let frame = host.wire().frame_scope();
    app.rig.hold_flush(true);
    typed(&mut app.tui, "A after<Esc>");
    for _ in 0..8 {
        host.poll_owned();
    }
    app.tui.key(Key::Char('u')).unwrap();
    assert!(app.editor.waiting());
    let draft_rd = app.tui.over().unwrap();
    let h = host.own().open(draft_rd, Rights::READ).unwrap();
    let mut shape = None;
    paint(&mut app.tui, &mut shape);
    control.write_all(b"B").unwrap();
    let mut admitted = Vec::new();
    let mut capped = false;
    let mut queued = super::Ahead::new();
    let end = Instant::now() + Duration::from_secs(30);
    while !finished(&host, h, &app.editor, &admitted) {
        assert!(
            Instant::now() < end,
            concat!(
                "PTY history did not settle: admitted={} capped={} ",
                "room={} waiting={} message={:?}"
            ),
            admitted.len(),
            capped,
            app.editor.input_room(),
            app.editor.waiting(),
            app.editor.message()
        );
        release(&mut control, &app.rig);
        host.poll_owned();
        host.serve();
        let event = super::pending_input(
            &mut queued,
            app.editor.input_room(),
            &mut |admit| Ok(super::terminal_input(admit, 1, None)?),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        let step = key(&mut app.tui, &mut admitted, event.as_ref());
        if step == Step::Changed {
            paint(&mut app.tui, &mut shape);
        }
        if !capped && !app.editor.input_room() {
            lookahead(&mut queued);
        }
        cap(&mut control, &app, &admitted, &mut capped);
    }
    assert!(capped);
    let expected: Vec<_> = std::iter::once(Key::Char('0'))
        .chain(std::iter::once(Key::Char('i')))
        .chain(payload().chars().skip(2).take(1497).map(Key::Char))
        .chain(std::iter::once(Key::Esc))
        .collect();
    assert_eq!(admitted, expected);
    drop(frame);
    let actual = source(&app);
    let mut serial = editor_rig("history-pty-serial");
    let keys = format!("A after<Esc>u0i{}<Esc>", &payload()[2..1499]);
    typed(&mut serial.tui, &keys);
    let oracle = source(&serial);
    std::fs::write(artifacts.join("actual.txt"), &actual.0).unwrap();
    std::fs::write(artifacts.join("serial.txt"), &oracle.0).unwrap();
    std::fs::write(
        artifacts.join("actual-history.txt"),
        format!("{:#?}", actual.1),
    )
    .unwrap();
    std::fs::write(
        artifacts.join("serial-history.txt"),
        format!("{:#?}", oracle.1),
    )
    .unwrap();
    assert_eq!(actual, oracle);
    term::leave().unwrap();
    control.write_all(b"D").unwrap();
}

fn release(control: &mut UnixStream, rig: &Rig) {
    let mut byte = [0];
    match control.read(&mut byte) {
        Ok(1) => {
            assert_eq!(byte, [b'R']);
            rig.hold_flush(false);
        }
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("release control: {other:?}"),
    }
}

pub fn key(
    tui: &mut Tui,
    admitted: &mut Vec<Key>,
    event: Option<&term::Event>,
) -> Step {
    if let Some(&term::Event::Key(key)) = event {
        let key = super::map(key);
        admitted.push(key);
        return tui.key(key).unwrap();
    }
    tui.tick().unwrap()
}

fn paint(tui: &mut Tui, shape: &mut Option<u64>) {
    let frame = tui.frame(80, 24).unwrap();
    painted(&frame, shape);
}

pub fn painted(frame: &reovim_client_tui::Frame, shape: &mut Option<u64>) {
    assert!(super::handoff(frame, 24, 80, shape, None, 24).is_ok());
}

fn lookahead(queued: &mut super::Ahead) {
    // A pointer batch may already own one terminal lookahead.
    let deadline = Instant::now() + Duration::from_secs(1);
    while queued.is_empty() && Instant::now() < deadline {
        queued.extend(term::poll(0).unwrap());
    }
    assert!(!queued.is_empty());
    let event = super::pending_input(queued, false, &mut |admit| {
        assert!(!admit);
        Ok(super::terminal_input(admit, 0, None)?)
    })
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(event.is_none());
    assert!(!queued.is_empty(), "full queue retains admitted lookahead");
    assert!(
        super::typed::next_pointer(&mut super::Ahead::new(), false)
            .unwrap_or_else(|error| panic!("{error}"))
            .is_none()
    );
}

fn cap(
    control: &mut UnixStream,
    app: &EditorRig,
    admitted: &[Key],
    capped: &mut bool,
) {
    if *capped || app.editor.input_room() {
        return;
    }
    assert_eq!(admitted.len(), 1024, "named terminal admission bound");
    assert!(app.editor.message().contains("1024 queued"));
    assert_eq!(source(app).0, b"before after\n");
    *capped = true;
    control.write_all(b"C").unwrap();
}

fn finished(
    host: &Host,
    h: reovim_client::Handle,
    editor: &Editor,
    admitted: &[Key],
) -> bool {
    if admitted.len() != 1500 || editor.waiting() {
        return false;
    }
    let calls = host.own();
    let mut ctx: &dyn reovim_client::Calls = &calls;
    !draft::Call(&mut ctx, h).status().unwrap().pending
}

fn source(app: &EditorRig) -> (Vec<u8>, history::Tree) {
    let draft = app.tui.over().unwrap();
    let over = ops::lookup(&app.host.own(), draft, "over").unwrap();
    let over = decode(&ops::bytes(&app.host.own(), over).unwrap()).unwrap();
    let mut client = app.rig.client();
    let bytes = client.read_all(over).unwrap();
    let h = client.open(over, Rights::READ).unwrap();
    let tree = history::Call(client.tree(), h).tree().unwrap();
    (bytes, tree)
}
