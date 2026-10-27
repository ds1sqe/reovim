//! Real controlling-terminal restoration across every exit path.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use reovim_host::term;
use rustix::termios::{SpecialCodeIndex as Code, Termios, tcgetattr};

#[test]
fn terminal_modes_are_restored() {
    if let Ok(mode) = std::env::var("REOVIM_TERMINAL_MODE") {
        child(&mode);
        return;
    }
    for mode in ["normal", "error", "panic", "full"] {
        restored(mode);
    }
}

fn restored(mode: &str) {
    let name = format!("reovim-term-{}-{mode}", std::process::id());
    let marker = std::env::temp_dir().join(format!("{name}.done"));
    let executable = std::env::current_exe().unwrap();
    let redirect = if mode == "error" { "</dev/null" } else { "" };
    let script = format!(
        "'{}' --exact terminal_modes_are_restored --nocapture {redirect}",
        executable.display()
    );
    let status = Command::new("tmux")
        .args(["-L", &name, "-f", "/dev/null", "new-session", "-d"])
        .args(["-e", &format!("REOVIM_TERMINAL_MODE={mode}")])
        .args(["-e", &format!("REOVIM_TERMINAL_MARKER={}", marker.display())])
        .arg(script)
        .env_remove("NO_COLOR")
        .env("SHELL", "/bin/bash")
        .status()
        .unwrap();
    assert!(status.success());
    if mode == "full" {
        wait_path(&marker.with_extension("ready"));
        let burst = "x".repeat(1536);
        assert!(
            Command::new("tmux")
                .args(["-L", &name, "send-keys", "-l", "--", &burst])
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(marker.with_extension("sent"), b"").unwrap();
    }
    let end = Instant::now() + Duration::from_secs(10);
    while !marker.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = Command::new("tmux").args(["-L", &name, "kill-server"]).status();
    assert!(marker.exists(), "{mode} did not restore terminal modes");
    std::fs::remove_file(marker).unwrap();
}

fn child(mode: &str) {
    let tty = std::fs::File::open("/dev/tty").unwrap();
    let original = tcgetattr(&tty).unwrap();
    let marker = std::path::PathBuf::from(
        std::env::var_os("REOVIM_TERMINAL_MARKER").unwrap(),
    );
    match mode {
        "normal" => {
            term::enter().unwrap();
            term::leave().unwrap();
        }
        "full" => stop_full(&tty, &marker),
        "error" => {
            let full =
                std::fs::File::options().write(true).open("/dev/full").unwrap();
            rustix::stdio::dup2_stdout(full).unwrap();
            assert!(term::enter().is_err());
        }
        "panic" => {
            term::enter().unwrap();
            assert!(
                std::panic::catch_unwind(|| panic!("restore probe")).is_err()
            );
        }
        _ => panic!("unknown terminal probe"),
    }
    same_modes(&original, &tcgetattr(tty).unwrap());
    std::fs::write(&marker, b"restored").unwrap();
}

fn wait_path(path: &Path) {
    let end = Instant::now() + Duration::from_secs(5);
    while !path.exists() && Instant::now() < end {
        std::thread::yield_now();
    }
    assert!(path.exists());
}

fn stop_full(tty: &std::fs::File, marker: &Path) {
    term::enter().unwrap();
    std::fs::write(marker.with_extension("ready"), b"").unwrap();
    wait_path(&marker.with_extension("sent"));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let pending = rustix::io::ioctl_fionread(tty).unwrap();
        if pending > 0 && 1536 - pending > 1024 {
            break;
        }
        assert!(Instant::now() < end, "reader never blocked on full FIFO");
        std::thread::yield_now();
    }
    term::leave().unwrap();
    std::fs::remove_file(marker.with_extension("ready")).unwrap();
    std::fs::remove_file(marker.with_extension("sent")).unwrap();
}

fn same_modes(before: &Termios, after: &Termios) {
    assert_eq!(before.input_modes, after.input_modes);
    assert_eq!(before.output_modes, after.output_modes);
    assert_eq!(before.control_modes, after.control_modes);
    assert_eq!(before.local_modes, after.local_modes);
    for code in [
        Code::VINTR,
        Code::VQUIT,
        Code::VERASE,
        Code::VKILL,
        Code::VEOF,
        Code::VTIME,
        Code::VMIN,
        Code::VSWTC,
        Code::VSTART,
        Code::VSTOP,
        Code::VSUSP,
        Code::VEOL,
        Code::VREPRINT,
        Code::VDISCARD,
        Code::VWERASE,
        Code::VLNEXT,
        Code::VEOL2,
    ] {
        assert_eq!(before.special_codes[code], after.special_codes[code]);
    }
    assert_eq!(before.line_discipline, after.line_discipline);
    assert_eq!(before.input_speed(), after.input_speed());
    assert_eq!(before.output_speed(), after.output_speed());
}

#[test]
fn split_utf8_returns_before_suffix_and_survives_resize_once() {
    if let Ok(root) = std::env::var("REOVIM_SPLIT_TERMINAL") {
        split_child(Path::new(&root));
        return;
    }
    let name = format!("reovim-split-{}", std::process::id());
    let root = std::env::temp_dir().join(&name);
    std::fs::create_dir(&root).unwrap();
    let script = format!(
        concat!(
            "'{}' --exact ",
            "split_utf8_returns_before_suffix_and_survives_resize_once ",
            "--nocapture"
        ),
        std::env::current_exe().unwrap().display(),
    );
    assert!(
        Command::new("tmux")
            .args(["-L", &name, "-f", "/dev/null", "new-session", "-d"])
            .args(["-x", "80", "-y", "24", "-e"])
            .arg(format!("REOVIM_SPLIT_TERMINAL={}", root.display()))
            .arg(script)
            .env_remove("NO_COLOR")
            .env("SHELL", "/bin/bash")
            .status()
            .unwrap()
            .success()
    );
    wait_file(&root, "ready");
    send_hex(&name, "c3");
    std::fs::write(root.join("sent"), b"").unwrap();
    wait_file(&root, "empty");
    assert!(
        Command::new("tmux")
            .args(["-L", &name, "resize-window", "-x", "100", "-y", "30"])
            .status()
            .unwrap()
            .success()
    );
    wait_file(&root, "resized");
    send_hex(&name, "a9");
    wait_file(&root, "done");
    let _ = Command::new("tmux")
        .args(["-L", &name, "kill-server"])
        .stderr(std::process::Stdio::null())
        .status();
    std::fs::remove_dir_all(root).unwrap();
}

fn wait_file(root: &Path, name: &str) {
    let end = Instant::now() + Duration::from_secs(5);
    while !root.join(name).exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(root.join(name).exists(), "terminal stage {name} missing");
}

fn send_hex(name: &str, byte: &str) {
    assert!(
        Command::new("tmux")
            .args(["-L", name, "send-keys", "-H", byte])
            .status()
            .unwrap()
            .success()
    );
}

fn split_child(root: &Path) {
    let tty = std::fs::File::open("/dev/tty").unwrap();
    let original = tcgetattr(&tty).unwrap();
    term::enter().unwrap();
    let raw = tcgetattr(&tty).unwrap();
    assert_eq!(raw.special_codes[Code::VMIN], 0);
    assert_eq!(raw.special_codes[Code::VTIME], 0);
    std::fs::write(root.join("ready"), b"").unwrap();
    wait_file(root, "sent");
    let end = Instant::now() + Duration::from_secs(2);
    while rustix::io::ioctl_fionread(&tty).unwrap() != 0 && Instant::now() < end
    {
        std::thread::yield_now();
    }
    assert_eq!(
        rustix::io::ioctl_fionread(&tty).unwrap(),
        0,
        "the actual reader consumed the held UTF8 prefix"
    );
    assert_eq!(term::poll(0).unwrap(), None);
    std::fs::write(root.join("empty"), b"").unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    let mut resized = false;
    while Instant::now() < end {
        match term::poll(1).unwrap() {
            Some(term::Event::Resize) => {
                resized = true;
                break;
            }
            None => {}
            event => panic!("prefix unexpectedly decoded: {event:?}"),
        }
    }
    assert!(resized);
    assert_eq!(term::size().unwrap(), (100, 30));
    std::fs::write(root.join("resized"), b"").unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    let mut decoded = false;
    while Instant::now() < end {
        match term::poll(1).unwrap() {
            Some(term::Event::Key(term::Key::Char('é'))) => {
                decoded = true;
                break;
            }
            None => {}
            event => panic!("suffix decoded incorrectly: {event:?}"),
        }
    }
    assert!(decoded);
    for _ in 0..8 {
        assert_eq!(term::poll(0).unwrap(), None);
    }
    term::leave().unwrap();
    same_modes(&original, &tcgetattr(tty).unwrap());
    std::fs::write(root.join("done"), b"").unwrap();
}
