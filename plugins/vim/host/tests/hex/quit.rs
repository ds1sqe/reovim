//! A real staged write has taken bytes, but needs more turns to seal.
//! A forced quit waits for it. Ctrl-C stops it on the old bytes.

use super::common::current_window;
use super::{Scene, Step, edited_mount};
use reovim_rig::{DISK_WAIT, save_state, typed};
use reovim_sdk::ops;
use std::fs::Permissions;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Over 64 MiB, so the view is paged and the save is a stream.
const PAGED: u64 = 68_000_000;
/// A copy is fed 64 KiB a turn: a small one is unsealed long enough.
const SMALL: u64 = 4_000_000;

/// Hold this for a whole test: each streams a paged file, and together
/// they push the saves of the other tests past the rig's time limit.
fn alone() -> MutexGuard<'static, ()> {
    static STREAM: Mutex<()> = Mutex::new(());
    STREAM.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Take turns until the stream of `name` has its first byte: the
/// Client feeds a named copy, and a write-all may write a file first.
fn staged(scene: &mut Scene, name: &str) {
    let until = Instant::now() + DISK_WAIT;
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
        assert!(!matches!(scene.tui.tick().unwrap(), Step::Quit(_)));
        std::thread::yield_now();
    }
}

fn cancelled(scene: &Scene, name: &str, sequence: u64) {
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.sequence, sequence);
    assert_eq!(state.phase, "failed");
    assert_eq!(state.error, "cancelled");
    let until = Instant::now() + DISK_WAIT;
    while scene.rig.staged(name).is_some() {
        assert!(Instant::now() < until, "unfinished copy left beside {name}");
        std::thread::yield_now();
    }
}

fn word(scene: &Scene) -> String {
    let ctx = scene.host.own();
    let rd = scene.rd("/self/vim/pending");
    let word = String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap();
    word.trim_start().replace('\n', "; ")
}

/// What the end of the write did. A busy machine can need more time
/// for a paged file than the rig's own limit gives.
fn finished(scene: &mut Scene) -> Step {
    let until = Instant::now() + DISK_WAIT;
    while save_state(&scene.host).unwrap().phase == "running" {
        assert!(Instant::now() < until, "the write has no result");
        let step = scene.tui.tick().unwrap();
        if matches!(step, Step::Quit(_)) {
            return step;
        }
        std::thread::yield_now();
    }
    reovim_rig::finish_write(&scene.host, &mut scene.tui)
}

/// `f` is shown and streamed; `other` is changed too when `two` is set.
fn writing(two: bool, setup: &str, first: &str) -> Scene {
    let name = if first.contains("copy") { "copy" } else { "f" };
    let bytes = if name == "copy" { SMALL } else { PAGED };
    let test = std::thread::current();
    let mut scene = Scene::sized(test.name().unwrap(), bytes, false);
    scene.rig.file("other", b"other\n");
    scene.rig.file("copy", b"old copy\n");
    let hidden = if two { ":e other<CR>x:e f<CR>" } else { "" };
    edited_mount(&mut scene, &format!("{setup}{hidden}"));
    typed(&mut scene.tui, first);
    staged(&mut scene, name);
    assert_eq!(save_state(&scene.host).unwrap().phase, "running");
    scene
}

fn first_byte(scene: &Scene, name: &str) -> u8 {
    let mut first = [1];
    let disk = std::fs::File::open(scene.rig.dir().join(name)).unwrap();
    disk.read_exact_at(&mut first, 0).unwrap();
    first[0]
}

/// The end that the same keys have when each waits for the one before.
fn completes(two: bool, first: &str, force: &str, end: Option<u8>) {
    let case = format!("two={two} {first} {force}");
    let mut scene = writing(two, "", first);
    assert!(!matches!(typed(&mut scene.tui, force), Step::Quit(_)), "{case}");
    let step = finished(&mut scene);
    let left = matches!(step, Step::Quit(_)).then_some(step);
    assert_eq!(left, end.map(Step::Quit), "{case}");
    assert_eq!(first_byte(&scene, "f"), 0xa0, "{case}");
    let all = two && first.contains('a');
    let small: &[u8] = if all { b"ther\n" } else { b"other\n" };
    assert_eq!(scene.rig.disk("other"), small, "{case}");
}

fn completes_every_force(first: &str) {
    for force in [":q!<CR>", "ZQ", ":qa!<CR>", ":cq<CR>"] {
        let code = u8::from(force == ":cq<CR>");
        let own = first != ":w<CR>";
        completes(false, first, force, Some(if own { 0 } else { code }));
        let end = match first {
            ":wqa<CR>" => Some(0),
            // `:q!` after `:w` abandons `f` and shows the other file.
            ":w<CR>" if matches!(force, ":q!<CR>" | "ZQ") => None,
            _ => Some(code),
        };
        completes(true, first, force, end);
    }
}

#[test]
fn forced_quits_wait_for_an_unsealed_write() {
    let _alone = alone();
    completes_every_force(":w<CR>");
}

#[test]
fn forced_quits_wait_for_an_unsealed_wq() {
    let _alone = alone();
    completes_every_force(":wq<CR>");
}

#[test]
fn forced_quits_wait_for_an_unsealed_forced_wq() {
    let _alone = alone();
    completes_every_force(":wq!<CR>");
}

#[test]
fn forced_quits_wait_for_an_unsealed_zz() {
    let _alone = alone();
    completes_every_force("ZZ");
}

#[test]
fn forced_quits_wait_for_an_unsealed_x() {
    let _alone = alone();
    completes_every_force(":x<CR>");
}

#[test]
fn forced_quits_wait_for_an_unsealed_write_all() {
    let _alone = alone();
    completes_every_force(":wqa<CR>");
}

#[test]
fn a_bound_quit_waits_for_an_unsealed_write() {
    let _alone = alone();
    for (command, code) in [("q!", 0), ("qa!", 0), ("cq", 1)] {
        let bind = format!(":bind <lt>Leader>k {command}<CR>");
        let mut scene = writing(false, &bind, ":w<CR>");
        let step = typed(&mut scene.tui, "<Space>k");
        assert!(!matches!(step, Step::Quit(_)), "{command}");
        let step = finished(&mut scene);
        assert_eq!(step, Step::Quit(code), "{command}");
        assert_eq!(first_byte(&scene, "f"), 0xa0, "{command}");
    }
}

/// A paged view takes `j` while a plain save runs. The quit that a
/// script asked for still waits, and the key with it.
#[test]
fn a_quit_by_a_script_waits_with_a_key_that_the_view_could_take() {
    let _alone = alone();
    let mut scene = writing(false, "", ":w<CR>");
    super::common::call(&scene.host, "cquit");
    assert!(!matches!(typed(&mut scene.tui, "j"), Step::Quit(_)));
    let waits = "waiting for write (1 queued), Ctrl-C stops it";
    assert_eq!(word(&scene), waits);
    assert_eq!(finished(&mut scene), Step::Quit(1));
    assert_eq!(first_byte(&scene, "f"), 0xa0);
}

#[test]
fn a_named_copy_is_whole_before_a_forced_quit_runs() {
    let _alone = alone();
    for (keys, code) in
        [("ZQ", 0), (":q!<CR>", 0), ("j:qa!<CR>", 0), (":cq<CR>", 1)]
    {
        let mut scene = writing(false, "", ":w! copy<CR>");
        assert!(!matches!(typed(&mut scene.tui, keys), Step::Quit(_)));
        let step = finished(&mut scene);
        assert_eq!(step, Step::Quit(code), "{keys}");
        let copy = std::fs::metadata(scene.rig.dir().join("copy")).unwrap();
        assert_eq!(copy.len(), SMALL, "{keys}");
        assert_eq!(first_byte(&scene, "copy"), 0xa0, "{keys}");
        assert_eq!(first_byte(&scene, "f"), 0, "{keys}");
    }
}

#[test]
fn ctrl_c_stops_an_unsealed_write_and_a_quit_then_leaves() {
    let _alone = alone();
    for first in [":w<CR>", ":wq<CR>", "ZZ", ":wqa<CR>"] {
        for (force, code) in
            [("ZQ", 0), (":q!<CR>", 0), (":qa!<CR>", 0), (":cq<CR>", 1)]
        {
            let mut scene = writing(false, "", first);
            let sequence = save_state(&scene.host).unwrap().sequence;
            let step = typed(&mut scene.tui, ":q!<CR><C-c>");
            assert!(!matches!(step, Step::Quit(_)), "{first} {force}");
            assert_eq!(scene.editor.message(), "Save stopped");
            assert_eq!(word(&scene), "not written: \"f\"");
            cancelled(&scene, "f", sequence);
            assert_eq!(scene.source_byte(0), 0xa0, "still changed");
            assert_eq!(typed(&mut scene.tui, force), Step::Quit(code));
            let disk = scene.rig.disk("f");
            assert_eq!(disk.len() as u64, PAGED, "{first} {force}");
            assert!(disk.iter().all(|&byte| byte == 0), "{first} {force}");
        }
    }
}

#[test]
fn ctrl_c_stops_a_named_copy_and_the_file_can_be_saved_again() {
    let _alone = alone();
    for (first, left) in [
        (":w! copy<CR>", "not written: \"copy\""),
        (":w new-copy<CR>", "not written: \"new-copy\""),
    ] {
        let name = if first.contains("new") { "new-copy" } else { "copy" };
        let mut scene = Scene::sized("stop-copy", SMALL, false);
        scene.rig.file("copy", b"old copy\n");
        edited_mount(&mut scene, "");
        typed(&mut scene.tui, first);
        scene.tui.tick().unwrap();
        let sequence = save_state(&scene.host).unwrap().sequence;
        staged(&mut scene, name);
        typed(&mut scene.tui, "ZQ<C-c>");
        assert_eq!(scene.editor.message(), "Save stopped");
        assert_eq!(word(&scene), left);
        cancelled(&scene, name, sequence);
        assert_eq!(scene.rig.disk("copy"), b"old copy\n");
        assert!(!scene.rig.dir().join("new-copy").exists());
        scene.go(":w<CR>");
        let saved = save_state(&scene.host).unwrap();
        assert_eq!(saved.phase, "done");
        assert!(saved.sequence > sequence);
        assert_eq!(first_byte(&scene, "f"), 0xa0);
        assert_eq!(typed(&mut scene.tui, ":q<CR>"), Step::Quit(0));
    }
}

#[test]
fn ctrl_c_names_every_file_a_write_all_leaves_unwritten() {
    let _alone = alone();
    let mut scene = Scene::sized("stop-all", PAGED, false);
    scene.rig.file("other", b"other\n");
    // Opened after the view of `f`, so the write-all comes to it last.
    scene.go("<C-w>v");
    edited_mount(&mut scene, "");
    scene.go("<C-w>w:e other<CR>x");
    assert_eq!(scene.editor.text(), "ther\n");
    typed(&mut scene.tui, ":wqa<CR>");
    let sequence = save_state(&scene.host).unwrap().sequence;
    staged(&mut scene, "f");
    typed(&mut scene.tui, ":qa!<CR><C-c>");
    assert_eq!(scene.editor.message(), "Save stopped");
    assert_eq!(word(&scene), "not written: \"f\", \"other\"");
    cancelled(&scene, "f", sequence);
    assert_eq!(first_byte(&scene, "f"), 0);
    assert_eq!(scene.rig.disk("other"), b"other\n");
    assert_eq!(scene.editor.text(), "ther\n");
    typed(&mut scene.tui, ":wqa<CR>");
    assert_eq!(finished(&mut scene), Step::Quit(0));
    assert_eq!(first_byte(&scene, "f"), 0xa0);
    assert_eq!(scene.rig.disk("other"), b"ther\n");
}

#[test]
fn after_a_cancel_the_quit_guard_still_shows_a_hidden_edit() {
    let _alone = alone();
    let mut scene = writing(true, "", ":w<CR>");
    let sequence = save_state(&scene.host).unwrap().sequence;
    assert!(!matches!(typed(&mut scene.tui, "<C-c>ZQ"), Step::Quit(_)));
    scene.tui.tick().unwrap();
    assert_eq!(scene.editor.text(), "ther\n");
    assert!(scene.editor.message().starts_with("E162:"));
    assert!(sequence > 0);
    assert_eq!(scene.source_byte(0), 0);
    assert_eq!(scene.go("ZQ"), Step::Quit(0));
    assert_eq!(first_byte(&scene, "f"), 0);
    assert_eq!(scene.rig.disk("other"), b"other\n");
}

#[test]
fn closing_a_split_in_a_frame_keeps_the_stream_with_its_draft() {
    let _alone = alone();
    let mut scene = Scene::sized("split-owned-stream", PAGED, false);
    edited_mount(&mut scene, "");
    scene.go("<C-w>v");
    let before = current_window(&scene.host);
    typed(&mut scene.tui, ":w<CR>");
    let state = save_state(&scene.host).unwrap();
    assert_eq!(state.phase, "running");
    staged(&mut scene, "f");
    let frame = scene.host.wire().frame_scope();
    assert!(!matches!(typed(&mut scene.tui, "<C-c>ZQ"), Step::Quit(_)));
    assert_ne!(current_window(&scene.host), before);
    assert_eq!(save_state(&scene.host).unwrap(), state);
    drop(frame);
    let end = Instant::now() + DISK_WAIT;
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

/// Nobody feeds the copy once a signal has ended the editor.
#[test]
fn a_signal_during_an_unsealed_write_ends_it_and_names_the_file() {
    let _alone = alone();
    for (keys, name) in [(":w<CR>", "f"), (":w! copy<CR>", "copy")] {
        let scene = writing(false, "", keys);
        let line = scene
            .editor
            .finish_save(&scene.host.own(), || panic!("waited for {name}"));
        let error = "E212: Can't open file for writing: cancelled";
        assert_eq!(line, Some(format!("not written: \"{name}\": {error}")));
    }
}

/// The save or quit behind a refused edit was typed for what is not there.
#[test]
fn a_denied_edit_drops_the_keys_behind_it() {
    let mut scene = Scene::text("hex-denied-typed");
    scene.go(":mount hex<CR>");
    assert!(!scene.editor.take_save_refused());
    scene.go("rA");
    assert!(scene.editor.message().starts_with("Edit refused"));
    assert!(scene.editor.take_save_refused());
    // The `r` came before the edit, so nothing was typed behind it.
    assert!(!scene.editor.takes_no_key());
}

/// The view's file is the text's: the same one lands after the view.
#[test]
fn a_save_that_failed_in_a_view_is_taken_back_after_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut scene = Scene::text("hex-failed-landed");
    let dir = scene.rig.dir().to_path_buf();
    let mode = |path, bits| {
        let mode = std::fs::Permissions::from_mode(bits);
        std::fs::set_permissions(dir.join(path), mode).unwrap();
    };
    scene.go(":mount hex<CR>10lrA");
    mode("f", 0o444);
    mode("", 0o555);
    scene.go(":w!<CR>");
    let error = save_state(&scene.host).unwrap().error;
    mode("", 0o755);
    mode("f", 0o644);
    assert!(error.starts_with("E212:"), "{error}");
    scene.go(":umount<CR>:w<CR>");
    assert_eq!(save_state(&scene.host).unwrap().phase, "done");
    assert_eq!(scene.go(":q<CR>"), Step::Quit(0));
    let ctx = scene.host.own();
    let line = scene.editor.finish_save(&ctx, || panic!("nothing runs"));
    assert_eq!(line, None);
}

/// A paged view takes keys while its save runs. What the failure finds
/// half typed is dropped, and the rest of it is no command of its own.
#[test]
fn a_failed_write_drops_the_rest_of_a_command_half_typed() {
    let _alone = alone();
    for (half, rest) in [("3", "l"), ("r", "5"), (",", "l")] {
        let mut scene = writing(false, ":bind ,l normal 3l<CR>", ":w<CR>");
        typed(&mut scene.tui, half);
        assert_eq!(save_state(&scene.host).unwrap().phase, "running");
        // The row does not show a binding half typed.
        assert!(half == "," || word(&scene) == half, "{half}");
        let dir = scene.rig.dir().to_path_buf();
        let mode = std::fs::metadata(&dir).unwrap().permissions();
        std::fs::set_permissions(&dir, Permissions::from_mode(0o555)).unwrap();
        finished(&mut scene);
        std::fs::set_permissions(&dir, mode).unwrap();
        let row = "Refused, keys are dropped until Esc; not written: \"f\"";
        assert_eq!(word(&scene), row, "{half}");
        let before = scene.tui.frame(80, 24).unwrap();
        typed(&mut scene.tui, rest);
        let after = scene.tui.frame(80, 24).unwrap();
        assert_eq!(before.cursor, after.cursor, "{half}");
        assert_eq!(before.lines, after.lines, "{half}");
        assert_eq!(word(&scene), row, "{half}");
        typed(&mut scene.tui, "<Esc>l");
        let moved = scene.tui.frame(80, 24).unwrap().cursor;
        assert_eq!(moved, (after.cursor.0, after.cursor.1 + 1), "{half}");
    }
}
