//! A save that finds no room for its writer waits for it. The tests hold
//! the room of the whole process, so they have a process of their own.
mod common;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use reovim_client::Host;
use reovim_client_tui::{Step, Tui};
use reovim_fs_api::copy;
use reovim_host::job::{self, Job};
use reovim_kernel_interface::Op;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{DISK_WAIT, Rig, opened, save_state, typed};
use reovim_sdk::store;
use reovim_text_api::{SAVE_RETRY, publish, write_guard};

/// What the host runs at once in one process.
const JOBS: usize = 64;

static ROOM: Mutex<()> = Mutex::new(());

/// Work that takes all the room there is for writers, until dropped.
struct Full {
    release: Option<Sender<()>>,
    ended: Receiver<()>,
    _jobs: Vec<Job<()>>,
    _alone: MutexGuard<'static, ()>,
}

impl Full {
    fn new() -> Self {
        let alone = ROOM.lock().unwrap_or_else(PoisonError::into_inner);
        let (release, held) = channel();
        let held = std::sync::Arc::new(Mutex::new(held));
        let (end, ended) = channel();
        let mut jobs = Vec::new();
        // Work that a scene has left takes its own time to end. Its room
        // is taken too, or a save finds it later.
        while jobs.len() < JOBS {
            let (held, end) = (held.clone(), end.clone());
            let wait = move || drop((held.lock().unwrap().recv(), end));
            match job::start(0, wait) {
                Ok(job) => jobs.push(job),
                Err(_) => std::thread::yield_now(),
            }
        }
        Self { release: Some(release), ended, _jobs: jobs, _alone: alone }
    }
}

impl Drop for Full {
    fn drop(&mut self) {
        self.release = None;
        // It says so once the last of the work has gone.
        let _ = self.ended.recv();
    }
}

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

fn scene(name: &str) -> Scene {
    let rig = Rig::new(name);
    rig.file("note", b"a\nb\nc\n");
    rig.file("there", b"old\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let plugins = common::one(editor.clone());
    let mut tui =
        opened(&host, plugins, rig.clipping(), "", Some("note"), None).unwrap();
    typed(&mut tui, "ix<Esc>");
    Scene { rig, host, editor, tui }
}

const fn left(step: Step) -> Option<u8> {
    if let Step::Quit(code) = step { Some(code) } else { None }
}

impl Scene {
    fn turn(&mut self) -> Option<u8> {
        self.host.poll_owned();
        left(self.tui.tick().unwrap())
    }

    fn phase(&self) -> (String, String) {
        let state = save_state(&self.host).unwrap();
        (state.phase, state.error)
    }

    fn end(&mut self) -> (String, String) {
        let deadline = Instant::now() + DISK_WAIT;
        while self.phase().0 == "running" {
            assert!(Instant::now() < deadline, "the save never ended");
            self.turn();
        }
        self.phase()
    }
}

/// The keys, the file they write and what it has then.
const SAVES: [(&str, &str, &[u8]); 7] = [
    (":w<CR>", "note", b"xa\nb\nc\n"),
    (":w!<CR>", "note", b"xa\nb\nc\n"),
    (":wa<CR>", "note", b"xa\nb\nc\n"),
    (":1,2w!<CR>", "note", b"xa\nb\n"),
    (":w new<CR>", "new", b"xa\nb\nc\n"),
    (":w! there<CR>", "there", b"xa\nb\nc\n"),
    (":2,3w! there<CR>", "there", b"b\nc\n"),
];

#[test]
fn a_save_without_room_for_its_writer_waits_and_then_writes() {
    for (keys, file, text) in SAVES {
        let mut it = scene("save-room-waits");
        let full = Full::new();
        typed(&mut it.tui, keys);
        for _ in 0..64 {
            it.turn();
            assert_eq!(it.phase(), ("running".into(), String::new()), "{keys}");
            assert_eq!(it.editor.message(), "writing", "{keys}");
        }
        drop(full);
        assert_eq!(it.end(), ("done".into(), String::new()), "{keys}");
        assert_eq!(it.rig.disk(file), text, "{keys}");
        assert_eq!(it.editor.message(), "written", "{keys}");
    }
}

#[test]
fn ctrl_c_ends_a_save_that_waits_for_room() {
    for (keys, file, _) in SAVES {
        let mut it = scene("save-room-stops");
        let full = Full::new();
        typed(&mut it.tui, keys);
        for _ in 0..8 {
            it.turn();
        }
        let before = std::fs::read(it.rig.dir().join(file)).ok();
        typed(&mut it.tui, "<C-c>");
        for _ in 0..64 {
            it.turn();
        }
        let (phase, error) = it.phase();
        assert_eq!(phase, "failed", "{keys}");
        assert!(error.ends_with("cancelled"), "{keys}: {error}");
        drop(full);
        for _ in 0..64 {
            it.turn();
        }
        let after = std::fs::read(it.rig.dir().join(file)).ok();
        assert_eq!(after, before, "{keys}");
    }
}

/// Each question of a range or a copy costs its text.
#[test]
fn a_waiting_range_or_copy_asks_at_a_pace() {
    for keys in [":1,2w!<CR>", ":w! there<CR>", ":2,3w! there<CR>"] {
        let mut it = scene("save-room-pace");
        let full = Full::new();
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        it.rig.observe(move |op| {
            let start = matches!(op, Op::Call { api, .. }
                if *api == store::hash()
                    || *api == copy::hash()
                    || *api == publish::hash()
                    || *api == write_guard::hash());
            count.set(count.get() + u128::from(start));
        });
        let began = Instant::now();
        typed(&mut it.tui, keys);
        for _ in 0..512 {
            it.turn();
        }
        let pauses = began.elapsed().as_nanos() / u128::from(SAVE_RETRY);
        let asked = asked.get();
        assert!(asked > 0, "{keys}: never asked");
        assert!(asked <= pauses + 1, "{keys}: {asked} in {pauses} pauses");
        drop(full);
        assert_eq!(it.end(), ("done".into(), String::new()), "{keys}");
    }
}

/// A copy of a mounted view reads the Buffer behind it, which has the
/// newest edit only once that has arrived.
#[test]
fn a_copy_waits_for_the_edit_that_is_on_its_way() {
    let mut it = scene("save-room-edit");
    typed(&mut it.tui, ":w<CR>");
    it.end();
    typed(&mut it.tui, ":mount hex<CR>");
    let host = it.host.clone();
    let frame = host.wire().frame_scope();
    typed(&mut it.tui, "r7:w! there<CR>");
    assert_eq!(it.phase(), ("running".into(), String::new()));
    assert_eq!(it.rig.disk("there"), b"old\n");
    drop(frame);
    assert_eq!(it.end(), ("done".into(), String::new()));
    assert_eq!(it.rig.disk("there"), b"7a\nb\nc\n");
}

/// Two changed files, the ways to leave them, and what each has then.
/// The one that is not saved is the one that a forced quit gives up.
const LEAVES: [(&str, &[u8], &[u8]); 9] = [
    (":w<CR>:q!<CR>:q!<CR>", b"old\n", b"xa\nb\nc\n"),
    (":w<CR>:qa!<CR>", b"old\n", b"xa\nb\nc\n"),
    (":wa<CR>:qa<CR>", b"yold\n", b"xa\nb\nc\n"),
    (":wa<CR>:qa!<CR>", b"yold\n", b"xa\nb\nc\n"),
    (":wa<CR>:q<CR>:q<CR>", b"yold\n", b"xa\nb\nc\n"),
    (":wqa<CR>", b"yold\n", b"xa\nb\nc\n"),
    (":xa<CR>", b"yold\n", b"xa\nb\nc\n"),
    (":wq<CR>:wq<CR>", b"yold\n", b"xa\nb\nc\n"),
    ("ZZZZ", b"yold\n", b"xa\nb\nc\n"),
];

#[test]
fn no_quit_leaves_without_a_save_that_waits_for_room() {
    for (keys, there, note) in LEAVES {
        let mut it = scene("save-room-quits");
        // The first save writes the file that `note` has.
        typed(&mut it.tui, ":split there<CR>iy<Esc><C-w>w");
        let full = Full::new();
        assert_eq!(left(typed(&mut it.tui, keys)), None, "{keys}");
        for _ in 0..64 {
            assert_eq!(it.turn(), None, "{keys}");
            assert_eq!(it.phase().0, "running", "{keys}");
        }
        drop(full);
        let deadline = Instant::now() + DISK_WAIT;
        while it.turn().is_none() {
            assert!(Instant::now() < deadline, "{keys}: never left");
        }
        assert_eq!(it.rig.disk("note"), note, "{keys}");
        assert_eq!(it.rig.disk("there"), there, "{keys}");
    }
}

/// The name is there and the disk cannot follow it.
#[test]
fn a_file_that_the_disk_fails_to_read_is_no_new_file() {
    let mut it = scene("save-room-failed");
    let link = it.rig.dir().join("loop");
    std::os::unix::fs::symlink("loop", link).unwrap();
    typed(&mut it.tui, ":e! loop<CR>");
    let why = "E503: \"loop\" is not a file or writable device";
    assert_eq!(it.editor.message(), why);
    assert_eq!(it.editor.text(), "xa\nb\nc\n");
}

/// The file goes while its save waits. It is told on leaving too.
#[test]
fn a_waiting_save_says_that_a_socket_took_the_place() {
    let mut it = scene("save-room-special");
    let full = Full::new();
    typed(&mut it.tui, ":w<CR>");
    let path = it.rig.dir().join("note");
    std::fs::remove_file(&path).unwrap();
    drop(std::os::unix::net::UnixListener::bind(path).unwrap());
    drop(full);
    let why = "E503: \"note\" is not a file or writable device";
    assert_eq!(it.end(), ("failed".into(), why.into()));
    let told = it.editor.finish_save(&it.host.own(), || panic!("no write"));
    assert_eq!(told, Some(format!("not written: \"note\": {why}")));
}
