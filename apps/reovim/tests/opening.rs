//! What an attached editor asks the server for before it shows a file.
//! Over a slow link each ask that waits for its answer is time in which
//! the screen stays empty.

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::Server;
use reovim_host::link;
use reovim_kernel_interface::wire::MAX_FRAME_BYTES;

/// A terminal of its own, gone on drop.
struct Terminal<'a>(&'a Path);

impl Terminal<'_> {
    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux")
            .arg("-S")
            .arg(self.0.join("tmux"))
            .args(["-f", "/dev/null"])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    fn screen(&self) -> String {
        self.tmux(&["capture-pane", "-p", "-t", "opening"])
    }
}

impl Drop for Terminal<'_> {
    fn drop(&mut self) {
        self.tmux(&["kill-server"]);
    }
}

/// Answers the first `most` requests and then nothing more.
fn relay(listener: &link::Listener, server: &str, most: usize) {
    let end = link::accept(listener).unwrap();
    let up = link::open(server).unwrap();
    for _ in 0..most {
        let Ok(request) = link::recv(&end, MAX_FRAME_BYTES) else { return };
        link::send(&up, &request, MAX_FRAME_BYTES).unwrap();
        let answer = link::recv(&up, MAX_FRAME_BYTES).unwrap();
        if link::send(&end, &answer, MAX_FRAME_BYTES).is_err() {
            return;
        }
    }
    // Until the editor leaves, its requests stay without an answer.
    while link::recv(&end, MAX_FRAME_BYTES).is_ok() {}
}

/// `name` is on the screen after at most `most` answers of the server.
fn shows(test: &str, name: &str, most: usize) {
    let server = Server::start(test);
    let file = server.dir.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "alpha\nbeta\n").unwrap();
    let socket = server.dir.join("relay");
    let socket = socket.to_str().unwrap();
    let listener = link::listen(socket).unwrap();
    let to = server.socket.clone();
    let answers = std::thread::spawn(move || relay(&listener, &to, most));
    let terminal = Terminal(&server.dir);
    let editor = common::app(&server.dir);
    let mut line = vec!["new-session", "-d", "-s", "opening"];
    line.extend(["-x", "80", "-y", "24", "-c"]);
    line.push(file.parent().unwrap().to_str().unwrap());
    let sets: Vec<String> = editor
        .get_envs()
        .filter_map(|(name, value)| {
            Some(format!("{}={}", name.to_str()?, value?.to_str()?))
        })
        .chain([format!("HOME={}", server.dir.display())])
        .collect();
    line.push("env");
    line.extend(sets.iter().map(String::as_str));
    line.push(editor.get_program().to_str().unwrap());
    line.extend(["tui", "--socket", socket]);
    line.push(file.file_name().unwrap().to_str().unwrap());
    terminal.tmux(&line);
    let start = Instant::now();
    while !terminal.screen().contains("beta") {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "no text after {most} answers:\n{}",
            terminal.screen()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(terminal);
    answers.join().unwrap();
}

#[test]
fn a_file_is_shown_after_few_answers() {
    shows("opening-flat", "note", 120);
}

/// The names above a file cost one walk, not one for each who asks.
#[test]
fn a_file_far_down_is_shown_after_few_answers() {
    shows("opening-deep", "a/b/c/d/e/f/g/note", 141);
}
