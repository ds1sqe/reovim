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
    for mode in ["normal", "error", "panic"] {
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
    match mode {
        "normal" => {
            term::enter().unwrap();
            term::leave().unwrap();
        }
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
    let marker = std::env::var_os("REOVIM_TERMINAL_MARKER").unwrap();
    std::fs::write(Path::new(&marker), b"restored").unwrap();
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
