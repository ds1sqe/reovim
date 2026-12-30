//! Hold a real Client's reply until it has given its terminal back.

use super::{Inbound, Kernel, Links, boot};
use crate::tui::history_tests::{ARTIFACTS, CHILD, SOCKET, Session, launch};
use reovim_rig::Rig;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn term_ends_a_client_while_its_server_is_quiet() {
    check("TERM", "term_ends_a_client_while_its_server_is_quiet");
}

#[test]
fn hup_ends_a_client_while_its_server_is_quiet() {
    check("HUP", "hup_ends_a_client_while_its_server_is_quiet");
}

#[test]
fn int_restores_the_terminal_even_with_a_held_reply() {
    check("INT", "int_restores_the_terminal_even_with_a_held_reply");
}

fn check(signal: &str, test: &str) {
    if std::env::var_os(CHILD).is_some() {
        client();
        return;
    }
    let rig = Rig::new(signal);
    rig.file("note", b"ready for input\n");
    let socket = rig.dir().join("server");
    let (kernel, _saves) = boot(rig.dir().to_str().unwrap(), &[], None)
        .unwrap_or_else(|error| panic!("{error}"));
    let mut links = Links::listen(socket.to_str().unwrap(), None, &kernel)
        .unwrap_or_else(|error| panic!("{error}"));
    let session = Session(format!("signal-{signal}-{}", std::process::id()));
    launch(
        &session,
        &socket,
        rig.dir(),
        &format!("server::signal_tests::{test}"),
    );
    session.run(&["set-window-option", "remain-on-exit", "on"]);
    hold_reply(&session, &mut links, &kernel);
    let pid = std::fs::read_to_string(rig.dir().join("pid")).unwrap();
    let status = Command::new("kill")
        .args([&format!("-{signal}"), &pid])
        .status()
        .unwrap();
    assert!(status.success());
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let state = session.output(&[
            "display-message",
            "-p",
            "-t",
            "history",
            "#{pane_dead} #{pane_dead_status}",
        ]);
        // tmux sees the terminal close before it has the exit code.
        if state.starts_with(b"1 ") && state != b"1 \n" {
            assert_eq!(state, b"1 0\n", "{signal} child failed");
            break;
        }
        assert!(Instant::now() < end, "{signal} left the terminal waiting");
        std::thread::yield_now();
    }
    assert_eq!(rig.disk("restored"), b"ended by a signal");
}

fn hold_reply(session: &Session, links: &mut Links, kernel: &Kernel) {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < end, "no first frame");
        let mut served = 0;
        while served < super::REMOTE_BATCH
            && links.step(kernel, Some(super::REMOTE_BUDGET))
        {
            served += 1;
        }
        let pane = session.output(&["capture-pane", "-p", "-t", "history"]);
        if String::from_utf8(pane).unwrap().contains("ready for input") {
            break;
        }
    }
    session.run(&["send-keys", "-t", "history", "x"]);
    loop {
        assert!(Instant::now() < end, "no request to hold");
        if !links.has_message() {
            std::thread::yield_now();
            continue;
        }
        if matches!(links.queued, Some(Inbound::Request { .. })) {
            return;
        }
        links.step(kernel, Some(Duration::ZERO));
    }
}

fn modes() -> Vec<u8> {
    let stty = Command::new("stty")
        .arg("-g")
        .stdin(Stdio::inherit())
        .output()
        .unwrap();
    assert!(stty.status.success());
    stty.stdout
}

fn client() {
    let root = PathBuf::from(std::env::var_os(ARTIFACTS).unwrap());
    let socket = std::env::var(SOCKET).unwrap();
    std::fs::write(root.join("pid"), std::process::id().to_string()).unwrap();
    let before = modes();
    let result = crate::tui::remote(&socket, None, &["note".into()]);
    assert_eq!(modes(), before);
    let screen = Command::new("tmux")
        .args(["display-message", "-p", "#{alternate_on}"])
        .output()
        .unwrap();
    assert_eq!(screen.stdout, b"0\n");
    let reason = result.unwrap_err().to_string();
    std::fs::write(root.join("restored"), reason).unwrap();
}

#[test]
fn a_server_with_nothing_to_do_sleeps() {
    if let Ok(root) = std::env::var(ARTIFACTS) {
        let served = super::run(&format!("{root}/server"), &root, None, &[]);
        panic!("the server ended: {:?}", served.err().map(|e| e.to_string()));
    }
    let rig = Rig::new("idle-server");
    let mut server = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "server::signal_tests::a_server_with_nothing_to_do_sleeps",
        ])
        .env(ARTIFACTS, rig.dir())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + reovim_rig::DISK_WAIT;
    // One that spins is ready to run at each look, also on a busy machine.
    let mut asleep = 0;
    while asleep < 50 && Instant::now() < end {
        let up = rig.dir().join("server").exists();
        asleep = if up && sleeps(server.id()) { asleep + 1 } else { 0 };
        std::thread::sleep(Duration::from_millis(1));
    }
    server.kill().unwrap();
    server.wait().unwrap();
    assert_eq!(asleep, 50, "the server never rests");
}

/// Whether no thread of `pid` runs or waits for a processor.
fn sleeps(pid: u32) -> bool {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).unwrap();
    tasks.flatten().all(|task| {
        let stat = std::fs::read_to_string(task.path().join("stat"));
        // The state follows the name, which stands in brackets.
        stat.is_ok_and(|s| s.rsplit(") ").next().unwrap().starts_with('S'))
    })
}
