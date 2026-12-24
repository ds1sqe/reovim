//! A large file whose mode, names or times change while it is edited.

use super::{
    Change, KEPT, LOST, PermissionsExt, Scene, View, first, put, save_state,
    typed,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn chmod(file: &Path, mode: u32) {
    let mode = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(file, mode).unwrap();
}

fn mode(file: &Path) -> u32 {
    std::fs::metadata(file).unwrap().permissions().mode() & 0o777
}

fn names(scene: &Scene) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(scene.rig.dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Wait until the refused copy is gone: the row speaks before that.
fn alone(scene: &mut Scene, case: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while names(scene) != ["f"] {
        assert!(Instant::now() < deadline, "{case}: {:?}", names(scene));
        scene.tui.tick().unwrap();
        std::thread::yield_now();
    }
}

/// A large file with an edit of its first byte, and that file's path.
fn edited() -> (Scene, PathBuf) {
    let mut scene = View::Paged.open();
    scene.go("10lrA");
    let file = scene.rig.dir().join("f");
    (scene, file)
}

/// Start `write`, make `change`, and let the save end in `phase`.
fn during(scene: &mut Scene, write: &str, change: impl Fn(), phase: &str) {
    let sequence = save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, write);
    assert_eq!(save_state(&scene.host).unwrap().phase, "running");
    change();
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    let ended = save_state(&scene.host).unwrap().phase;
    assert_eq!(ended, phase, "{}", scene.editor.message());
}

#[test]
fn edits_of_a_large_file_are_saved_after_its_mode_changes() {
    let (mut scene, file) = edited();
    chmod(&file, 0o600);
    // Rows not read before still come from the file.
    scene.go("3125001G");
    assert!(scene.editor.text().contains("02faf080:"));
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!((first(&scene), mode(&file)), (0xa0, 0o600));
    // The undo reads the bytes from before that save.
    scene.go("ggu");
    chmod(&file, 0o640);
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!((first(&scene), mode(&file)), (0, 0o640));
}

#[test]
fn edits_of_a_large_file_given_a_second_name_can_be_kept() {
    let (mut scene, file) = edited();
    let (alias, copy) =
        (scene.rig.dir().join("alias"), scene.rig.dir().join("copy"));
    std::fs::hard_link(&file, &alias).unwrap();
    scene.go(":w<CR>");
    let told = scene.editor.message();
    assert!(told.contains("has other names and is too large"), "{told}");
    assert!(View::Paged.shows(&scene, 0xa0));
    scene.go(":w copy<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!(std::fs::read(copy).unwrap()[0], 0xa0);
    assert_eq!(std::fs::read(&alias).unwrap()[0], 0);
    std::fs::remove_file(alias).unwrap();
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!(first(&scene), 0xa0);
}

#[test]
fn a_new_mode_during_a_large_save_is_kept_and_stops_nothing() {
    let (mut scene, file) = edited();
    during(&mut scene, ":w<CR>", || chmod(&file, 0o600), "done");
    assert_eq!((first(&scene), mode(&file)), (0xa0, 0o600));
}

#[test]
fn a_new_time_during_a_large_save_is_told_as_a_write() {
    let (mut scene, _) = edited();
    let sequence = save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, ":w!<CR>");
    Change::Touched.make(&scene);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    assert_eq!(scene.editor.message(), LOST);
    assert_eq!(first(&scene), 0);
    assert!(View::Paged.shows(&scene, 0xa0));
}

#[test]
fn a_write_in_place_during_a_large_save_is_told_as_one_before_it() {
    for write in [":w<CR>", ":w!<CR>", ":w copy<CR>"] {
        let (mut scene, file) = edited();
        during(&mut scene, write, || put(&file, b'N'), "failed");
        assert_eq!(scene.editor.message(), LOST, "{write}");
        assert_eq!(first(&scene), b'N', "{write}");
        assert!(View::Paged.shows(&scene, 0xa0), "{write}");
        alone(&mut scene, write);
        scene.go(":w<CR>");
        assert_eq!(scene.editor.message(), LOST, "{write}");
        scene.go(":e!<CR>");
        assert!(View::Paged.shows(&scene, b'N'), "{write}");
    }
}

#[test]
fn a_large_file_is_saved_through_a_symbolic_link() {
    // Under a name of its own: an open file keeps its first name.
    let mut scene = View::Hex.open();
    let (file, link) =
        (scene.rig.dir().join("large"), scene.rig.dir().join("link"));
    let large = std::fs::File::create(&file).unwrap();
    large.set_len(68_000_000).unwrap();
    std::os::unix::fs::symlink("large", &link).unwrap();
    let before = names(&scene);
    scene.go(":umount<CR>:e link<CR>:mount hex<CR>10lrA");
    for byte in [0xa0, 0] {
        scene.go(":w<CR>");
        assert_eq!(scene.editor.message(), "written");
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&file).unwrap()[0], byte);
        assert_eq!(names(&scene), before);
        scene.go("u");
    }
}

#[test]
fn a_plain_reload_never_drops_edits_of_another_client() {
    let mut scene = View::Paged.open();
    let _peer = super::peer_edit(&scene);
    let theirs = Change::InPlace.make(&scene);
    for _ in 0..2 {
        scene.go(":e<CR>");
        assert_eq!(scene.editor.message(), KEPT);
    }
    scene.go(":e!<CR>");
    assert!(View::Paged.shows(&scene, theirs), "{}", scene.editor.message());
    // With no edit anywhere a plain one takes the file.
    super::put(&scene.rig.dir().join("f"), b'O');
    scene.go(":e<CR>");
    assert!(View::Paged.shows(&scene, b'O'), "{}", scene.editor.message());
}
