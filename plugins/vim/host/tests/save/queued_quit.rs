//! A forced quit typed during a save ends as it does after the save.

use super::common::call;
use super::{Editor, Host, Rc, Rig, SaveSource, Step, Tui, fixture, typed};
use super::{lines, said, saving, second};
use reovim_kernel_interface::Error;

const WRITE_QUITS: [&str; 4] = [":wq!<CR>", ":wq<CR>", "ZZ", ":x<CR>"];
const FORCES: [&str; 4] = [":q!<CR>", "ZQ", ":qa!<CR>", ":cq<CR>"];
const OLD: [&[u8]; 2] = [b"before\n", b"second\n"];
const NEW: [&[u8]; 2] = [b"xbefore\n", b"ysecond\n"];

/// Where the keys end, and which of `file` and `other` reach the disk.
#[derive(Clone, Copy, Debug, PartialEq)]
struct End {
    left: Option<u8>,
    saved: [bool; 2],
}

const fn left(code: u8, saved: [bool; 2]) -> End {
    End { left: Some(code), saved }
}

const fn open(saved: [bool; 2]) -> End {
    End { left: None, saved }
}

/// When the keys after the first command arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Speed {
    /// The write has ended.
    Fast,
    /// The write is sealed and still running.
    Sealed,
    /// The Client waits for the server to take the bytes.
    Capture,
}

/// `file` and `other` on disk; `other` changed and shown.
pub struct Scene {
    pub rig: Rig,
    pub editor: Rc<Editor>,
    pub disk: [Rc<SaveSource>; 2],
    pub host: Rc<Host>,
    pub tui: Tui,
    pub left: Option<u8>,
    pub result: Result<(), Error>,
}

impl Scene {
    /// `before` runs in `file`, which needs `ix<Esc>` to be changed.
    pub fn new(before: &str) -> Self {
        let name = std::thread::current();
        let (rig, file, host, mut tui, editor) =
            super::with_editor(name.name().unwrap(), "", Rig::utilities);
        let other = second(&rig, &host);
        typed(&mut tui, before);
        typed(&mut tui, ":b1<CR>");
        let disk = [file, other];
        Self { rig, editor, disk, host, tui, left: None, result: Ok(()) }
    }

    fn step(&mut self, step: Step) {
        if let Step::Quit(code) = step {
            assert_eq!(self.left.replace(code), None);
        }
    }

    pub fn keys(&mut self, keys: &str) {
        if self.left.is_none() {
            let step = typed(&mut self.tui, keys);
            self.step(step);
        }
    }

    pub fn turn(&mut self) {
        self.host.poll_owned();
        self.host.serve();
        if self.left.is_none() {
            let step = self.tui.tick().unwrap();
            self.step(step);
        }
    }

    /// Let every write end, with these bytes on disk.
    pub fn settle_as(&mut self, disk: [&[u8]; 2]) {
        self.settle();
        assert_eq!([0, 1].map(|at| self.disk[at].bytes()), disk);
    }

    /// Let every write end. After an exit only a sealed one is left.
    pub fn settle(&mut self) {
        // After a held capture each turn takes one key, and the longest
        // case still has two typed quits to read.
        let mut quiet = 0;
        while quiet < 16 {
            let held = self.disk.iter().find(|disk| disk.started());
            held.inspect(|disk| disk.complete(self.result));
            let busy = held.is_some()
                || self.left.is_none() && saving(&self.host).phase == "running";
            quiet = (quiet + 1) * u32::from(!busy);
            self.turn();
        }
    }

    pub fn saved(&self) -> [bool; 2] {
        [0, 1].map(|at| {
            let bytes = self.disk[at].bytes();
            assert!(bytes == OLD[at] || bytes == NEW[at], "{bytes:?}");
            bytes == NEW[at]
        })
    }

    fn end(&mut self) -> End {
        self.settle();
        End { left: self.left, saved: self.saved() }
    }
}

fn run(before: &str, keys: &[&str], speed: Speed) -> Scene {
    let mut scene = Scene::new(before);
    let host = scene.host.clone();
    let frame = (speed == Speed::Capture).then(|| host.wire().frame_scope());
    scene.keys(keys[0]);
    match speed {
        Speed::Fast => scene.settle(),
        Speed::Sealed => {}
        Speed::Capture => {
            while !scene.disk.iter().any(|disk| disk.started()) {
                host.poll_owned();
                host.serve();
            }
        }
    }
    for keys in &keys[1..] {
        scene.keys(keys);
        if speed == Speed::Fast {
            scene.settle();
        }
    }
    if speed != Speed::Fast {
        // The save is still held, so no key after it has run.
        assert_eq!(saving(&host).phase, "running", "{keys:?}");
        assert_eq!(scene.left, None, "{keys:?}");
        assert_eq!(scene.saved(), [false, false], "{keys:?}");
    }
    drop(frame);
    scene
}

/// The same end whether the save is fast or slow.
fn ends(before: &str, keys: &[&str], expected: End) {
    for speed in [Speed::Fast, Speed::Sealed, Speed::Capture] {
        let mut scene = run(before, keys, speed);
        assert_eq!(scene.end(), expected, "{before:?} {keys:?} {speed:?}");
    }
}

#[test]
fn a_write_quit_of_the_only_changed_file_leaves_with_its_own_code() {
    for first in WRITE_QUITS {
        for force in FORCES {
            ends("", &[first, force], left(0, [false, true]));
        }
    }
}

#[test]
fn a_write_quit_shows_the_other_file_before_a_forced_quit_runs() {
    for first in WRITE_QUITS {
        for force in FORCES {
            let code = u8::from(force == ":cq<CR>");
            ends("ix<Esc>", &[first, force], left(code, [false, true]));
        }
    }
}

#[test]
fn a_write_all_writes_every_file_before_a_forced_quit_runs() {
    for force in FORCES {
        ends("", &[":wqa<CR>", force], left(0, [false, true]));
        ends("ix<Esc>", &[":wqa<CR>", force], left(0, [true, true]));
        let code = u8::from(force == ":cq<CR>");
        ends("ix<Esc>", &[":wa<CR>", force], left(code, [true, true]));
    }
}

#[test]
fn a_plain_write_ends_before_a_forced_quit_runs() {
    let saved = [false, true];
    for force in FORCES {
        let code = u8::from(force == ":cq<CR>");
        ends("", &[":w<CR>", force], left(code, saved));
    }
    ends("ix<Esc>", &[":w<CR>", ":q!<CR>"], open(saved));
    ends("ix<Esc>", &[":w<CR>", ":q!<CR>", ":q!<CR>"], left(0, saved));
    ends("ix<Esc>", &[":w<CR>", "ZQ", ":qa!<CR>"], left(0, saved));
    ends("ix<Esc>", &[":w<CR>", ":qa!<CR>"], left(0, saved));
    ends("ix<Esc>", &[":wq!<CR>", "j:q!<CR>"], left(0, saved));
}

#[test]
fn a_forced_quit_runs_after_the_split_its_write_closes() {
    let split = |file, keys: &[&str], expected| {
        ends(&format!("{file}:b1<CR>:split<CR>"), keys, expected);
    };
    for force in [":q!<CR>", "ZQ"] {
        let keys = [":wq<CR>", force, force];
        split("", &keys[..2], left(0, [false, true]));
        split("ix<Esc>", &keys[..2], open([false, true]));
        split("ix<Esc>", &keys, left(0, [false, true]));
        split("", &[":wqa<CR>", force], left(0, [false, true]));
        split("ix<Esc>", &[":wqa<CR>", force], left(0, [true, true]));
    }
}

#[test]
fn a_forced_quit_runs_after_every_line_of_a_global_write() {
    for (force, code) in [("ZQ", 0), (":qa!<CR>", 0), (":cq<CR>", 1)] {
        let (_rig, file, _host, mut tui) = fixture("global-quit");
        typed(&mut tui, "olast<Esc>:g/./.w!<CR>");
        assert!(!matches!(typed(&mut tui, force), Step::Quit(_)));
        file.complete(Ok(()));
        tui.tick().unwrap();
        assert_eq!(file.bytes(), b"before\n");
        file.complete(Ok(()));
        assert_eq!(tui.tick().unwrap(), Step::Quit(code), "{force}");
        assert_eq!(file.bytes(), b"last\n", "{force}");
    }
}

#[test]
fn a_failed_write_drops_the_forced_quit_that_waited() {
    for (before, first, force) in [
        ("", ":w<CR>", ":q!<CR>"),
        ("", ":wq<CR>", ":cq<CR>"),
        ("", ":wqa<CR>", ":q!<CR>"),
        ("ix<Esc>", ":wq!<CR>", ":q!<CR>"),
        ("ix<Esc>", "ZZ", "ZQ"),
        ("ix<Esc>", ":wqa<CR>", ":qa!<CR>"),
        ("ix<Esc>", ":wa<CR>", ":cq<CR>"),
    ] {
        let case = format!("{before:?} {first} {force}");
        let mut scene = run(before, &[first, force], Speed::Sealed);
        scene.result = Err(Error::Denied);
        assert_eq!(scene.end(), open([false, false]), "{case}");
        assert_eq!(lines(&mut scene.tui)[0], "ysecond", "{case}");
        let message = said(&mut scene.tui);
        assert!(message.starts_with("E212:"), "{case}: {message}");
        // The dropped quit does not come back with the next write.
        scene.result = Ok(());
        scene.keys("<Esc>:w<CR>");
        assert_eq!(scene.end(), open([false, true]), "{case}");
    }
}

#[test]
fn a_quit_typed_after_one_of_two_writes_failed_is_dropped_too() {
    let mut scene = run("ix<Esc>", &[":wa<CR>"], Speed::Sealed);
    scene.disk[0].complete(Err(Error::Denied));
    scene.turn();
    assert!(scene.disk[1].started());
    scene.keys(":qa!<CR>");
    assert_eq!(scene.end(), open([false, true]));
}

/// `:wa` passes over a buffer with no name and names it in an error.
/// No write failed, so the quit after it still runs.
#[test]
fn a_write_all_that_skips_an_unnamed_buffer_keeps_the_quit_after_it() {
    let new = "ix<Esc>:new<CR>iz<Esc>";
    for all in [":wa<CR>", ":wqa<CR>", ":xa<CR>"] {
        for speed in [Speed::Fast, Speed::Sealed, Speed::Capture] {
            let mut scene = run(new, &[all, ":qa!<CR>"], speed);
            assert_eq!(scene.end(), left(0, [true, true]), "{all} {speed:?}");
        }
        let mut scene = run(new, &[all], Speed::Sealed);
        call(&scene.host, "cquit");
        assert_eq!(scene.end(), left(1, [true, true]), "{all} by a script");
        let mut scene = run(new, &[all], Speed::Sealed);
        assert_eq!(scene.end(), open([true, true]), "{all}");
        let message = said(&mut scene.tui);
        assert!(message.starts_with("E141:"), "{all}: {message}");
    }
}

/// Another program calls the command itself, with no queue to wait in.
#[test]
fn a_forced_quit_called_by_a_script_waits_for_the_save_before_it() {
    for (before, first, code, saved) in [
        ("", ":w<CR>", 1, [false, true]),
        ("ix<Esc>", ":wa<CR>", 1, [true, true]),
        ("", ":wq<CR>", 0, [false, true]),
        ("ix<Esc>", ":wq<CR>", 1, [false, true]),
    ] {
        let mut scene = run(before, &[first], Speed::Sealed);
        call(&scene.host, "cquit");
        scene.turn();
        assert_eq!(scene.left, None, "{first}");
        assert_eq!(scene.end(), left(code, saved), "{first}");
    }
}

#[test]
fn a_failed_write_drops_the_forced_quit_a_script_asked_for() {
    let mut scene = run("", &[":w<CR>"], Speed::Sealed);
    call(&scene.host, "cquit");
    scene.result = Err(Error::Denied);
    assert_eq!(scene.end(), open([false, false]));
}
