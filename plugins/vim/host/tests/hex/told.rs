//! `!` goes over a change on the disk once a row has told of it.

use super::behind::OVER;
use super::{Change, LOST, REFUSED, Scene, Step, View, completed, first, peer};

/// The files here are small, or replaced: no view has lost its bytes.
const CASES: [(View, Change); 5] = [
    (View::Text, Change::InPlace),
    (View::Text, Change::SameBytes),
    (View::Hex, Change::Renamed),
    (View::Hex, Change::InPlace),
    (View::Paged, Change::Renamed),
];

/// `write` is refused with the words for the disk, and nothing is lost.
fn asks(scene: &mut Scene, write: &str, theirs: u8, case: &str) {
    assert_ne!(scene.go(write), Step::Quit(0), "{case}");
    assert_eq!(scene.editor.message(), REFUSED, "{case}");
    assert_eq!(first(scene), theirs, "{case}");
}

#[test]
fn the_first_forced_write_asks_and_the_next_one_writes() {
    for (view, change) in CASES {
        // One large save is enough.
        let count = if view == View::Paged { 1 } else { 4 };
        let writes = [":w!<CR>", ":wa!<CR>", ":wq!<CR>", ":x!<CR>"];
        for write in &writes[..count] {
            let case = format!("{view:?} {change:?} {write}");
            let mut scene = view.open();
            let (edit, mine) = view.edit();
            scene.go(edit);
            let theirs = change.make(&scene);
            asks(&mut scene, write, theirs, &case);
            assert!(view.shows(&scene, mine), "{case}");
            scene.go(write);
            assert_eq!(first(&scene), mine, "{case}");
        }
    }
}

/// The lines of a range go over the whole file.
#[test]
fn a_forced_write_of_some_lines_asks_too() {
    let mut scene = View::Text.open();
    let theirs = Change::InPlace.make(&scene);
    asks(&mut scene, ":1w!<CR>", theirs, "range");
    scene.go(":1w!<CR>");
    assert_eq!(first(&scene), b'y');
}

/// A row tells of one version of the file and not of the next.
#[test]
fn a_forced_write_asks_again_after_another_change() {
    let mut scene = View::Text.open();
    scene.go("rZ");
    for change in [Change::Renamed, Change::SameBytes, Change::Touched] {
        let theirs = change.make(&scene);
        asks(&mut scene, ":w!<CR>", theirs, &format!("{change:?}"));
    }
    scene.go(":w!<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!(first(&scene), b'Z');
}

#[test]
fn a_forced_write_after_checktime_told_writes_at_once() {
    let mut scene = View::Text.open();
    scene.go("rZ");
    Change::Renamed.make(&scene);
    scene.go(":checktime<CR>");
    let said = scene.editor.message();
    assert!(said.contains("has changed"), "{said}");
    scene.go(":w!<CR>");
    assert_eq!(scene.editor.message(), "written");
    assert_eq!(first(&scene), b'Z');
}

/// A row for the disk and W12 for the other Client: neither tells of
/// both.
#[test]
fn a_window_that_is_behind_asks_for_the_disk_first() {
    for told in [false, true] {
        let mut scene = View::Text.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, "rP");
        if told {
            scene.go("rZ:w<CR>");
            let said = scene.editor.message();
            assert!(said.starts_with("W12: changed in another"), "{said}");
        }
        let theirs = Change::Renamed.make(&scene);
        asks(&mut scene, ":w!<CR>", theirs, &format!("{told}"));
        if !told {
            scene.go(":w!<CR>");
            let said = scene.editor.message();
            assert!(said.starts_with("W12: changed in another"), "{said}");
            assert_eq!(first(&scene), theirs);
        }
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), OVER, "{told}");
        assert_eq!(first(&scene), if told { b'Z' } else { b'y' });
    }
}

#[test]
fn a_file_that_is_gone_is_written_by_the_first_forced_write() {
    for view in [View::Text, View::Hex] {
        let mut scene = view.open();
        scene.go(view.edit().0);
        std::fs::remove_file(scene.rig.dir().join("f")).unwrap();
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), "written", "{view:?}");
        assert_eq!(first(&scene), view.edit().1, "{view:?}");
    }
}

/// The old bytes around the edit are gone, so to ask would promise a write
/// that cannot be. `elsewhere`: an edit not told of changes nothing in that.
fn lost_for_every_write(below: &str, elsewhere: &str) {
    let mut scene = View::Paged.open();
    scene.go(&format!("10lrA{below}"));
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, elsewhere);
    let theirs = Change::InPlace.make(&scene);
    for write in [":w!", ":w!", ":wa!", ":wq!", ":x!", ":wqa!"] {
        let case = format!("{below} {elsewhere} {write}");
        let left = scene.go(&format!("{write}<CR>"));
        assert_ne!(left, Step::Quit(0), "{case}");
        assert_eq!(scene.editor.message(), LOST, "{case}");
        assert_eq!(first(&scene), theirs, "{case}");
    }
}

#[test]
fn a_forced_write_of_a_lost_file_says_each_time_what_is_left() {
    for below in ["", ":umount<CR>"] {
        for elsewhere in ["", ":mount hex<CR>12lrB"] {
            lost_for_every_write(below, elsewhere);
        }
    }
}
