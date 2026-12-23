//! Native production composition with only two looks Drivers injected.

mod folds;
mod terminal;
mod virtuals;
mod yank;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct Session {
    socket: String,
}

impl Session {
    fn command(&self, args: &[&str]) -> String {
        let out = Command::new("tmux")
            .args(["-L", &self.socket])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn screen(&self, ansi: bool) -> String {
        let flags = if ansi { "-pe" } else { "-p" };
        self.command(&["capture-pane", flags, "-t", "signs"])
    }

    fn wait(&self, expected: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !self.screen(false).contains(expected) {
            assert!(
                Instant::now() < end,
                "wanted {expected:?}:\n{}",
                self.screen(false)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_row(&self, expected: &str, right: bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !source_row(self, right).starts_with(expected) {
            assert!(
                Instant::now() < end,
                "wanted {expected:?}:\n{}",
                self.screen(false)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn keys(&self, keys: &str) {
        self.command(&["send-keys", "-t", "signs", "-l", keys]);
    }

    fn set(&self, options: &str) {
        self.keys(&format!(":set {options}"));
        self.command(&["send-keys", "-t", "signs", "Enter"]);
    }

    fn capture(&self, name: &str) {
        if let Some(path) = std::env::var_os("REOVIM_SIGN_CAPTURE") {
            let path = PathBuf::from(path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(
                path.join(format!("{name}.ansi")),
                self.screen(true),
            )
            .unwrap();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = Command::new("tmux")
            .args(["-L", &self.socket, "kill-server"])
            .output();
    }
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn start(root: &Path, fixture: &str) -> Session {
    std::fs::create_dir_all(root.join("config")).unwrap();
    let session =
        Session { socket: format!("reovim-{fixture}-{}", std::process::id()) };
    let binary = std::env::current_exe().unwrap();
    let syntax = if fixture == "syntax-folds" {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        format!(
            "REOVIM_SYNTAX_MODULE={} REOVIM_SYNTAX_PARSER_DIR={} ",
            quoted(&root.join("target/syntax.rvm")),
            quoted(&root.join("target/syntax/site/parser"))
        )
    } else {
        String::new()
    };
    let command = format!(
        concat!(
            "env {}REOVIM_SIGN_ROOT={} REOVIM_LOOKS_FIXTURE={} ",
            "XDG_CONFIG_HOME={} {} --ignored ",
            "--exact tui::sign_journey::terminal::child --nocapture; ",
            "echo $? > {}"
        ),
        syntax,
        quoted(root),
        fixture,
        quoted(&root.join("config")),
        quoted(&binary),
        quoted(&root.join("exit"))
    );
    session.command(&[
        "new-session",
        "-d",
        "-s",
        "signs",
        "-x",
        "80",
        "-y",
        "24",
        "-c",
        root.to_str().unwrap(),
        "bash",
        "-c",
        &command,
    ]);
    session
}

fn source_row(session: &Session, right: bool) -> String {
    let screen = session.screen(false);
    let row = screen.lines().nth(2).unwrap_or("");
    let (left, other) = row.split_once('│').unwrap_or((row, ""));
    if right { other.into() } else { left.into() }
}

fn cursor_x(session: &Session) -> String {
    session
        .command(&["display-message", "-p", "-t", "signs", "#{cursor_x}"])
        .trim()
        .into()
}

fn click(session: &Session, col: usize, cursor: &str) {
    session.keys("2G$");
    let ready = Instant::now() + Duration::from_secs(5);
    while !matches!(cursor_x(session).as_str(), "14" | "52") {
        assert!(
            Instant::now() < ready,
            "end-of-line frame missing: cursor={}\n{}",
            cursor_x(session),
            session.screen(false)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    session.keys(&format!("\x1b[<0;{col};3M\x1b[<0;{col};3m"));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let x = session.command(&[
            "display-message",
            "-p",
            "-t",
            "signs",
            "#{cursor_x}",
        ]);
        if x.trim() == cursor {
            break;
        }
        assert!(Instant::now() < end, "cursor {x}, expected {cursor}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The exit code of an editor whose quit saves nothing.
fn exit_code(root: &Path) -> String {
    exit_code_within(root, Duration::from_secs(5))
}

/// As [`exit_code`], of a quit that saves or has a save before it.
fn saving_exit_code(root: &Path) -> String {
    exit_code_within(root, reovim_rig::DISK_WAIT)
}

fn exit_code_within(root: &Path, limit: Duration) -> String {
    let end = Instant::now() + limit;
    loop {
        let code = match std::fs::read_to_string(root.join("exit")) {
            Ok(code) => code,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                String::new()
            }
            Err(error) => panic!("exit status in {}: {error}", root.display()),
        };
        if !code.trim().is_empty() {
            return code.trim().into();
        }
        assert!(Instant::now() < end, "child did not exit: {}", root.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn two_sign_providers_follow_number_modes_in_native_splits() {
    let root = std::env::temp_dir()
        .join(format!("reovim-signs-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = b"alpha text\nsecond text\nthird text\n";
    std::fs::write(root.join("note"), source).unwrap();
    let session = start(&root, "signs");
    session.wait("Hsecond text");
    session.keys("\x17v");
    for (mode, row) in [
        ("yes", "H  2 second text"),
        ("auto", "H  2 second text"),
        ("no", "  2 second text"),
        ("number", " H  second text"),
    ] {
        session.set(&format!("nu scl={mode}"));
        session.wait_row(row, false);
        session.capture(&format!("numbered-{mode}"));
    }
    session.keys("\x17l");
    for (mode, row) in [
        ("yes", "Hsecond text"),
        ("auto", "Hsecond text"),
        ("no", "second text"),
        ("number", "Hsecond text"),
    ] {
        session.set(&format!("nonu scl={mode}"));
        session.wait_row(row, true);
        session.capture(&format!("plain-{mode}"));
    }
    click(&session, 42, "42");
    session.capture("sign-click-line-start");
    click(&session, 1, "4");
    session.capture("number-sign-click-line-start");
    session.keys(":qa\r");
    assert_eq!(exit_code(&root), "0");
    assert_eq!(std::fs::read(root.join("note")).unwrap(), source);
    std::fs::remove_dir_all(root).unwrap();
}
