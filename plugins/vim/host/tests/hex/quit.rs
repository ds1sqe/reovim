//! A real staged write has taken bytes, but needs more turns to seal.

use super::common::current_window;
use super::{Scene, Step, edited_mount};
use reovim_rig::{save_state, typed};
use std::os::unix::fs::FileExt;
use std::time::{Duration, Instant};

fn staged(scene: &Scene, name: &str) {
    let until = Instant::now() + Duration::from_secs(5);
    let mut first = [0];
    loop {
        if let Some(path) = scene.rig.staged(name)
            && let Ok(file) = std::fs::File::open(path)
            && file.read_exact_at(&mut first, 0).is_ok()
        {
            assert_eq!(first, [0xa0]);
            return;
        }
        assert!(Instant::now() < until, "the writer has no first byte");
        std::thread::yield_now();
    }
}

fn cancelled(scene: &Scene, name: &str, sequence: u64) {
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.sequence, sequence);
    assert_eq!(state.phase, "failed");
    assert_eq!(state.error, "cancelled");
    let until = Instant::now() + Duration::from_secs(5);
    while scene.rig.staged(name).is_some() {
        assert!(Instant::now() < until, "unfinished copy left beside {name}");
        std::thread::yield_now();
    }
}

fn quit_paged(bind: &str, keys: &str, code: u8) {
    let case = if bind.is_empty() { "paged-quit" } else { "bound-quit" };
    let mut scene = Scene::large(case);
    edited_mount(&mut scene, bind);
    typed(&mut scene.tui, ":w<CR>");
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.phase, "running");
    staged(&scene, "f");
    let step = typed(&mut scene.tui, keys);
    assert_eq!(step, Step::Quit(code), "{bind} {keys}");
    cancelled(&scene, "f", state.sequence);
    let disk = scene.rig.disk("f");
    assert_eq!(disk[0], 0);
    assert_eq!(disk.get(99_999_999), Some(&0));
    assert!(disk[1..].iter().all(|&byte| byte == 0));
}

#[test]
fn forced_quits_leave_an_unsealed_paged_write_on_its_old_bytes() {
    for (keys, code) in
        [("ZQ", 0), (":q!<CR>", 0), (":qa!<CR>", 0), (":cq<CR>", 1)]
    {
        quit_paged("", keys, code);
    }
}

#[test]
fn forced_exit_bindings_cancel_an_unsealed_paged_write() {
    for (command, code) in [("q!", 0), ("qa!", 0), ("cq", 1)] {
        let bind = format!(":bind <lt>Leader>k {command}<CR>");
        quit_paged(&bind, "<Space>k", code);
    }
}

#[test]
fn a_returned_quit_closes_one_split_and_stops_the_stream_after_a_frame() {
    let mut scene = Scene::large("split-returned-quit");
    edited_mount(&mut scene, ":bind jx set number<CR>");
    scene.go("<C-w>v");
    let before = current_window(&scene.host);
    typed(&mut scene.tui, ":w<CR>");
    let running = save_state(&scene.host).unwrap();
    assert_eq!(running.phase, "running");
    staged(&scene, "f");
    let frame = scene.host.wire().frame_scope();
    scene.tui.tick().unwrap();
    drop(frame);

    // The paged view can already have taken j when Z arrives.
    assert!(!matches!(typed(&mut scene.tui, "jZQ"), Step::Quit(_)));
    assert_ne!(current_window(&scene.host), before);
    cancelled(&scene, "f", running.sequence);
    assert_eq!(scene.rig.disk("f")[0], 0);
    assert_eq!(scene.source_byte(0), 0xa0);
}

#[test]
fn a_forced_quit_discards_a_named_copy_in_progress() {
    for (keys, code) in
        [("ZQ", 0), (":q!<CR>", 0), ("j:qa!<CR>", 0), (":cq<CR>", 1)]
    {
        let mut scene = Scene::large("quit-copy");
        scene.rig.file("copy", b"old copy\n");
        edited_mount(&mut scene, "");
        typed(&mut scene.tui, ":w! copy<CR>");
        scene.tui.tick().unwrap();
        let state = save_state(&scene.host).unwrap();
        assert_eq!(state.phase, "running");
        staged(&scene, "copy");
        assert_eq!(typed(&mut scene.tui, keys), Step::Quit(code), "{keys}");
        cancelled(&scene, "copy", state.sequence);
        assert_eq!(scene.rig.disk("copy"), b"old copy\n");
    }
}

#[test]
fn a_remaining_split_can_see_its_cancelled_write_and_save_again() {
    let mut scene = Scene::large("quit-copy-split");
    edited_mount(&mut scene, "");
    scene.go("<C-w>v");
    typed(&mut scene.tui, ":w copy<CR>");
    scene.tui.tick().unwrap();
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.phase, "running");
    staged(&scene, "copy");
    assert!(!matches!(typed(&mut scene.tui, ":q!<CR>"), Step::Quit(_)));
    scene.tui.tick().unwrap();
    cancelled(&scene, "copy", state.sequence);
    assert!(!scene.rig.dir().join("copy").exists());
    assert_eq!(scene.source_byte(0), 0xa0);
    scene.go(":w<CR>");
    let saved = save_state(&scene.host).unwrap();
    assert_eq!(saved.phase, "done");
    assert!(saved.sequence > state.sequence);
    assert_eq!(typed(&mut scene.tui, ":q<CR>"), Step::Quit(0));
}

#[test]
fn after_a_cancel_the_quit_guard_still_shows_a_hidden_edit() {
    let mut scene = Scene::large("quit-save-hidden");
    scene.rig.file("other", b"other\n");
    edited_mount(&mut scene, ":e other<CR>x:e f<CR>");
    typed(&mut scene.tui, ":w<CR>");
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.phase, "running");
    staged(&scene, "f");
    assert!(!matches!(typed(&mut scene.tui, "ZQ"), Step::Quit(_)));
    scene.tui.tick().unwrap();
    assert_eq!(scene.editor.text(), "ther\n");
    assert!(scene.editor.message().starts_with("E162:"));
    cancelled(&scene, "f", state.sequence);
    assert_eq!(scene.source_byte(0), 0);
    assert_eq!(scene.go("ZQ"), Step::Quit(0));
    assert_eq!(scene.rig.disk("other"), b"other\n");
}

#[test]
fn closing_a_split_in_a_frame_keeps_the_stream_with_its_draft() {
    let mut scene = Scene::large("split-owned-stream");
    edited_mount(&mut scene, "");
    scene.go("<C-w>v");
    let before = current_window(&scene.host);
    typed(&mut scene.tui, ":w<CR>");
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.phase, "running");
    staged(&scene, "f");
    let frame = scene.host.wire().frame_scope();
    assert!(!matches!(typed(&mut scene.tui, "ZQ"), Step::Quit(_)));
    assert_ne!(current_window(&scene.host), before);
    assert_eq!(save_state(&scene.host).unwrap(), state);
    drop(frame);
    let end = Instant::now() + Duration::from_secs(20);
    while save_state(&scene.host).unwrap().phase == "running" {
        assert!(Instant::now() < end, "save did not finish");
        scene.host.poll_owned();
        scene.host.serve();
        scene.tui.tick().unwrap();
    }
    let saved = save_state(&scene.host).unwrap();
    assert_eq!(saved.sequence, state.sequence);
    assert_eq!(saved.phase, "done");
    assert_eq!(scene.rig.disk("f")[0], 0xa0);
    assert!(scene.rig.staged("f").is_none());
}
