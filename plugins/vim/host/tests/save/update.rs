//! `:up[date]` is `:w` for a changed draft or a file that is gone, and
//! nothing otherwise, whatever name, range or `!` it has.

use super::queued_quit::Scene;
use super::said;

fn on_disk(scene: &Scene, name: &str) -> Option<Vec<u8>> {
    std::fs::read(scene.rig.dir().join(name)).ok()
}

/// `plain` on the screen, with these keys typed in it.
fn plain(keys: &str) -> Scene {
    let mut scene = Scene::new("");
    scene.rig.file("plain", b"one\ntwo\nthree\n");
    scene.rig.file("other", b"old\n");
    scene.keys(&format!(":e plain<CR>{keys}"));
    scene
}

#[test]
fn update_of_an_unchanged_file_does_nothing() {
    for keys in [":up", ":up!", ":up new", ":up! other", ":1,2up new", ":1up"] {
        let mut scene = plain("");
        let before = std::fs::metadata(scene.rig.dir().join("plain")).unwrap();
        scene.keys(&format!("{keys}<CR>"));
        scene.settle();
        let after = std::fs::metadata(scene.rig.dir().join("plain")).unwrap();
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_eq!(on_disk(&scene, "new"), None, "{keys}");
        assert_eq!(on_disk(&scene, "other").unwrap(), b"old\n", "{keys}");
        let said = said(&mut scene.tui);
        assert!(!said.contains("written") && !said.contains('E'), "{said}");
    }
}

#[test]
fn update_of_a_changed_file_is_a_write() {
    let (own, copy) = (Some(&b"xone\ntwo\nthree\n"[..]), Some(&b"old\n"[..]));
    for (keys, file, bytes, word) in [
        (":up<CR>", "plain", own, "written"),
        (":upda<CR>", "plain", own, "written"),
        (":update<CR>", "plain", own, "written"),
        (":up new<CR>", "new", own, "written"),
        (":up other<CR>", "other", copy, "E13:"),
        (":up! other<CR>", "other", own, "written"),
        (":1,2up<CR>", "plain", Some(b"one\ntwo\nthree\n"), "E140:"),
        (":1,2up new<CR>", "new", Some(b"xone\ntwo\n"), "written"),
        (":9up<CR>", "plain", Some(b"one\ntwo\nthree\n"), "E16:"),
    ] {
        let mut scene = plain("ix<Esc>");
        scene.keys(keys);
        scene.settle();
        assert_eq!(on_disk(&scene, file).as_deref(), bytes, "{keys}");
        let said = said(&mut scene.tui);
        assert!(said.contains(word), "{keys}: {said}");
    }
}

#[test]
fn update_writes_a_file_that_is_not_there() {
    let mut scene = plain("");
    std::fs::remove_file(scene.rig.dir().join("plain")).unwrap();
    scene.keys(":up<CR>");
    scene.settle();
    assert_eq!(on_disk(&scene, "plain").unwrap(), b"one\ntwo\nthree\n");
    let mut scene = plain(":e fresh<CR>:up<CR>");
    scene.settle();
    assert_eq!(on_disk(&scene, "fresh").unwrap(), b"");
}

#[test]
fn update_of_a_buffer_with_no_name_asks_for_one_only_when_it_changed() {
    let mut scene = plain(":new<CR>:up<CR>");
    assert!(!said(&mut scene.tui).contains("E32"));
    scene.keys("ix<Esc>:up<CR>");
    assert!(said(&mut scene.tui).contains("E32"));
}

/// As behind `:w`: the quit runs once the file is written.
#[test]
fn update_keeps_a_forced_quit_waiting() {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":up<CR>:qa!<CR>");
    assert_eq!(scene.left, None);
    scene.settle();
    assert_eq!((scene.left, scene.saved()), (Some(0), [false, true]));
}
