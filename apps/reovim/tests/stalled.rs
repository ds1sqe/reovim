//! Keys typed in one go behind a save, in a terminal, while the server is
//! stopped. A save waits two seconds for it and is refused then.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::{Server, app};

/// The text on the screen, which no file has.
const TEXT: &[u8] = b"ONE\ntwo\n";

/// A server with an editor of `a.txt` in a terminal of its own.
struct Pane(Server);

impl Drop for Pane {
    fn drop(&mut self) {
        self.0.signal("CONT");
        let _ = self.command().arg("kill-server").output();
    }
}

impl Pane {
    fn open(test: &str) -> Self {
        let pane = Self(Server::start(test));
        pane.0.file("a.txt", b"one\ntwo\n");
        pane.0.file("old", b"old\n");
        let editor = format!(
            "'{}' tui --socket '{}' a.txt; echo $? > exit; exec sleep 600",
            env!("CARGO_BIN_EXE_reovim"),
            pane.0.socket,
        );
        pane.tmux(&["new-session", "-d", "-x", "120", "-y", "9", &editor]);
        pane.shows("a.txt  1:1");
        pane.types(":s/one/ONE\r");
        pane.shows("[+]");
        pane
    }

    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        for (name, value) in app(&self.0.dir).get_envs() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command
            .env("XDG_RUNTIME_DIR", &self.0.dir)
            .env("SHELL", "/bin/sh")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .current_dir(&self.0.dir)
            .args(["-f", "/dev/null", "-S"])
            .arg(self.0.dir.join("t"));
        command
    }

    fn tmux(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn types(&self, keys: &str) {
        self.tmux(&["send-keys", "-l", "--", keys]);
    }

    /// Wait for what `done` finds. What never comes fails with the screen.
    fn until(&self, wanted: &str, done: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        let screen = || self.tmux(&["capture-pane", "-p"]);
        while !done(&screen()) {
            assert!(Instant::now() < end, "no {wanted}:\n{}", screen());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn shows(&self, word: &str) {
        self.until(word, |screen| screen.contains(word));
    }

    fn leaves(&self, code: &str) {
        let exit = self.0.dir.join("exit");
        self.until("exit", |_| {
            std::fs::read_to_string(&exit).is_ok_and(|said| said == code)
        });
    }
}

/// `save` is refused, and nothing typed behind it runs.
fn refused(test: &str, save: &str, name: &str) {
    let pane = Pane::open(test);
    let quits = [":q", ":q!", ":wq", ":x", ":qa!", ":wqa", "ZZ"];
    for (at, behind) in quits.into_iter().chain(["ddihello"]).enumerate() {
        pane.0.signal("STOP");
        pane.types(&format!("{save}\r{behind}\r"));
        pane.shows("Refused, keys are dropped until Esc");
        pane.shows(&format!("not written: \"{name}\""));
        pane.0.signal("CONT");
        pane.types("\u{1b}");
        pane.until("end of the refusal", |screen| !screen.contains("Refused"));
        // The editor is there, with its text as it was.
        pane.types(&format!(":w! after{at}\r"));
        let after = pane.0.dir.join(format!("after{at}"));
        // Only then has the editor its answer, and the next save starts.
        pane.until("later save", |screen| {
            screen.contains("written") && !screen.contains("not written")
        });
        assert_eq!(std::fs::read(&after).unwrap(), TEXT);
        assert_eq!(pane.0.disk("old"), b"old\n", "{save} {behind}");
        assert_eq!(pane.0.disk("a.txt"), b"one\ntwo\n", "{save} {behind}");
    }
    pane.types(":q!\r");
    pane.leaves("0\n");
}

#[test]
fn nothing_runs_behind_a_refused_save() {
    refused("stalled-own", ":w", "a.txt");
}

#[test]
fn nothing_runs_behind_a_refused_copy() {
    refused("stalled-copy", ":w! old", "old");
}

#[test]
fn nothing_runs_behind_refused_lines() {
    refused("stalled-lines", ":1,2w! old", "old");
}

#[test]
fn nothing_runs_behind_refused_lines_over_the_own_file() {
    refused("stalled-over", ":1w!", "a.txt");
}

#[test]
fn nothing_runs_behind_a_refused_append() {
    refused("stalled-append", ":w >> old", "old");
}

/// The server is back before the two seconds are over.
#[test]
fn a_copy_before_a_quit_outlasts_a_short_stall() {
    for (at, (save, old)) in [
        (":w! old", "ONE\ntwo\n"),
        (":1,1w! old", "ONE\n"),
        (":w >> old", "old\nONE\ntwo\n"),
    ]
    .into_iter()
    .enumerate()
    {
        let pane = Pane::open(&format!("stalled-short-{at}"));
        pane.0.signal("STOP");
        pane.types(&format!("{save}\r:wq\r"));
        pane.0.signal("CONT");
        pane.leaves("0\n");
        assert_eq!(pane.0.disk("old"), old.as_bytes(), "{save}");
        assert_eq!(pane.0.disk("a.txt"), TEXT, "{save}");
    }
}

#[test]
fn ctrl_c_leaves_a_server_that_never_answers() {
    let pane = Pane::open("stalled-never");
    pane.0.signal("STOP");
    pane.types(":w! old\r:wq\r");
    pane.shows("not written: \"old\"");
    pane.shows("The server does not answer. Ctrl-C twice leaves.");
    pane.types("\u{3}\u{3}");
    pane.leaves("1\n");
    assert_eq!(pane.0.disk("old"), b"old\n");
}

/// A name with `..` is looked up first, and that goes unanswered too.
#[test]
fn nothing_runs_behind_a_refused_name_above_the_directory() {
    for (at, save) in
        [":1w! ../old", ":w >> ../old", ":w! ../old"].into_iter().enumerate()
    {
        let pane = Pane::open(&format!("stalled-above-{at}"));
        std::fs::create_dir(pane.0.dir.join("sub")).unwrap();
        pane.types(":cd sub\r:pwd\r");
        pane.shows("/sub");
        pane.0.signal("STOP");
        pane.types(&format!("{save}\r:q!\r"));
        pane.shows("Refused, keys are dropped until Esc");
        pane.shows("not written: \"../old\"");
        pane.0.signal("CONT");
        pane.types("\u{1b}");
        pane.until("end of the refusal", |shown| !shown.contains("Refused"));
        assert_eq!(pane.0.disk("old"), b"old\n", "{save}");
        pane.types(&format!("{save}\r:q!\r"));
        pane.leaves("0\n");
        assert_ne!(pane.0.disk("old"), b"old\n", "{save}");
    }
}

/// Whether the file is still there is not known, so `:up` is refused.
#[test]
fn nothing_runs_behind_an_update_that_cannot_look() {
    for (at, (save, name)) in
        [(":up", "a.txt"), (":1up!", "a.txt"), (":up >> old", "old")]
            .into_iter()
            .enumerate()
    {
        let pane = Pane::open(&format!("stalled-up-{at}"));
        pane.types(":w\r");
        pane.shows("written");
        std::fs::remove_file(pane.0.dir.join("a.txt")).unwrap();
        pane.0.signal("STOP");
        pane.types(&format!("{save}\r:q!\r"));
        pane.shows("Refused, keys are dropped until Esc");
        pane.shows(&format!("not written: \"{name}\""));
        pane.0.signal("CONT");
        pane.types("\u{1b}");
        pane.until("end of the refusal", |shown| !shown.contains("Refused"));
        pane.types(":w! after\r");
        pane.until("later save", |shown| {
            shown.contains("written") && !shown.contains("not written")
        });
        pane.types(":q!\r");
        pane.leaves("0\n");
        assert_eq!(pane.0.disk("after"), TEXT, "{save}");
    }
}
