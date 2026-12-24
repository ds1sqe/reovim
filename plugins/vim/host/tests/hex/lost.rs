//! Every refusal of a large file whose old bytes are gone, and the way out.

use reovim_rig::status;

use super::{Change, LOST, LOST_CLEAN, View, completed, peer, put};

const BELOW: &str = "68000000 bytes; mount a view to inspect\n";

#[test]
fn each_refusal_of_a_lost_file_names_it_and_the_command_that_loads_it() {
    for (edit, told) in [("10lrA", LOST), ("", LOST_CLEAN)] {
        let mut scene = View::Paged.open();
        scene.go(edit);
        let theirs = Change::InPlace.make(&scene);
        let all = if edit.is_empty() { ":w" } else { ":wa" };
        for keys in [":w", ":w!", ":w copy", all, ":umount"] {
            scene.go(&format!("{keys}<CR>"));
            assert_eq!(scene.editor.message(), told, "{keys} {edit:?}");
        }
        assert!(!scene.rig.dir().join("copy").exists());
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "");
        assert!(View::Paged.shows(&scene, theirs), "{edit:?}");
    }
}

#[test]
fn a_lost_file_without_its_view_is_refused_and_loaded_alike() {
    for (edit, told) in [("10lrA", LOST), ("", LOST_CLEAN)] {
        let mut scene = View::Paged.open();
        scene.go(&format!("{edit}:umount<CR>"));
        assert_eq!(scene.editor.text(), BELOW);
        let theirs = Change::InPlace.make(&scene);
        for keys in [":w", ":w!", ":w copy", ":mount hex"] {
            scene.go(&format!("{keys}<CR>"));
            assert_eq!(scene.editor.message(), told, "{keys} {edit:?}");
        }
        scene.go(":e<CR>");
        if !edit.is_empty() {
            assert!(scene.editor.message().starts_with("E37:"));
            scene.go(":e!<CR>");
        }
        assert_eq!(scene.editor.message(), "", "{edit:?}");
        scene.go(":mount hex<CR>");
        assert!(View::Paged.shows(&scene, theirs), "{edit:?}");
        scene.go("10lrB:wa<CR>");
        assert_eq!(super::first(&scene), 0xbe, "{edit:?}");
    }
}

#[test]
fn a_file_replaced_under_its_unmounted_text_is_loaded_too() {
    let mut scene = View::Paged.open();
    scene.go("10lrA:umount<CR>");
    let theirs = Change::Renamed.make(&scene);
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), super::REFUSED);
    scene.go(":e!<CR>:mount hex<CR>");
    assert!(View::Paged.shows(&scene, theirs), "{}", scene.editor.message());
}

#[test]
fn a_lost_file_in_another_window_is_told_as_such() {
    let mut scene = View::Paged.open();
    scene.go("10lrA:umount<CR>:split other<CR>");
    Change::InPlace.make(&scene);
    scene.go(":wa<CR>");
    assert_eq!(
        scene.editor.message(),
        "W12: changed on disk, edits cannot be saved. \
         :e! in its window drops them: \"f\""
    );
}

#[test]
fn a_lost_file_can_be_left_and_opened_again() {
    for keys in [":bd!<CR>", ":e! other<CR>"] {
        let mut scene = View::Paged.open();
        scene.go("10lrA");
        let theirs = Change::InPlace.make(&scene);
        scene.go(keys);
        scene.go(":e f<CR>:mount hex<CR>");
        let message = scene.editor.message();
        assert!(View::Paged.shows(&scene, theirs), "{keys}: {message}");
    }
}

/// Both Clients have edits, and one of them asks for the file.
fn two_clients(write: &str, umount: &str, mount: &str) {
    let mut scene = View::Paged.open();
    let (host, mut tui) = super::peer(&scene);
    super::completed(&host, &mut tui, ":mount hex<CR>10lrB");
    scene.go(&format!(":e!<CR>13lrA{umount}"));
    let theirs = Change::InPlace.make(&scene);
    scene.go(&format!("{write}:e!<CR>"));
    assert_eq!(scene.editor.message(), "", "{write} {umount}");
    scene.go(mount);
    let text = scene.editor.text();
    assert!(View::Paged.shows(&scene, theirs), "{write} {umount} {text}");
}

#[test]
fn a_lost_file_with_edits_of_two_clients_is_loaded_in_either() {
    for write in ["", ":w<CR>"] {
        two_clients(write, "", "");
        two_clients(write, ":umount<CR>", ":mount hex<CR>");
    }
}

/// The text here is older than theirs, which is named before it goes.
#[test]
fn a_lost_file_another_client_edited_last_takes_a_second_try() {
    let mut scene = View::Paged.open();
    scene.go("10lrA:umount<CR>");
    let (host, mut tui) = super::peer(&scene);
    super::completed(&host, &mut tui, ":mount hex<CR>12lrB");
    let theirs = Change::InPlace.make(&scene);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), super::KEPT);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), "");
    scene.go(":mount hex<CR>");
    assert!(View::Paged.shows(&scene, theirs), "{}", scene.editor.text());
}

/// Cause and command stand on a row of 80 cells, whatever the name is.
#[test]
fn the_row_of_a_lost_file_has_the_cause_and_the_command_whole() {
    let mut scene = View::Paged.open();
    let notices = reovim_plugin_notifications::boot();
    scene.host.load("notifications", notices.module, notices.drivers).unwrap();
    let dir = scene.rig.dir().join("some/dir");
    std::fs::create_dir_all(&dir).unwrap();
    let lost = "W12: changed on disk, edits cannot be saved. :e!";
    for (name, setup, write, row) in [
        ("own", "10lrA", ":w", format!("{lost} drops them: \"some/")),
        (
            "other",
            "10lrA:umount<CR>:split other<CR>",
            ":wa",
            format!("{lost} in its window drops them: \"some"),
        ),
        ("clean", "", ":w", "W12: changed on disk. :e! loads it: \"".into()),
    ] {
        let name = format!("{name}-of-a-usual-length.bin");
        let file = std::fs::File::create(dir.join(&name)).unwrap();
        file.set_len(68_000_000).unwrap();
        scene.go(&format!(":e! some/dir/{name}<CR>:mount hex<CR>{setup}"));
        put(&dir.join(&name), b'N');
        scene.go(&format!("{write}<CR>"));
        let said = status(&mut scene.tui);
        assert!(said.starts_with(&row), "{name}: {said}");
        scene.go(":only!<CR>");
    }
}

/// The edit is another Client's, so nothing of this one's is lost.
#[test]
fn a_lost_file_that_another_client_edited_is_loaded_by_one_who_left_it() {
    let mut scene = View::Paged.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, ":mount hex<CR>");
    scene.go(":bd!<CR>");
    completed(&host, &mut tui, "11lrB");
    Change::InPlace.make(&scene);
    scene.go(":checktime<CR>");
    assert_eq!(scene.editor.message(), LOST_CLEAN);
}
