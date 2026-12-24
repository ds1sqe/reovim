//! Another program acts while the disk stores the copy of a save.

use super::{
    Change, Editor, REFUSED, Scene, View, completed, first, one, opened,
};
use reovim_host::fs::{HeldSave, hold_save, hold_swap};
use reovim_rig::{save_state, typed};
use std::time::{Duration, Instant};

const DURING: [Change; 3] =
    [Change::InPlace, Change::Renamed, Change::SameBytes];
const VIEWS: [View; 3] = [View::Text, View::Hex, View::Paged];

const NEW: &str = "\"new\" WARNING: The file has been changed since reading \
                   it!!! (add ! to override)";

/// Type `write`, act on file `name` once its copy is synced, and return
/// what the save then says.
fn during(
    scene: &mut Scene,
    (write, name): (&str, &str),
    act: impl FnOnce(&Scene),
) -> String {
    let held = hold_save(scene.rig.dir().join(name).to_str().unwrap());
    while_held(scene, held, write, act)
}

fn while_held(
    scene: &mut Scene,
    held: HeldSave,
    write: &str,
    act: impl FnOnce(&Scene),
) -> String {
    let sequence = save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, write);
    let deadline = Instant::now() + Duration::from_secs(60);
    while !held.reached() {
        assert!(Instant::now() < deadline, "{write} never synced");
        scene.tui.tick().unwrap();
    }
    act(scene);
    drop(held);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    scene.editor.message()
}

#[test]
fn a_write_refuses_a_change_made_while_its_copy_syncs() {
    for (view, change) in
        VIEWS.iter().flat_map(|view| DURING.map(|change| (*view, change)))
    {
        let case = format!("{view:?} {change:?}");
        let mut scene = view.open();
        let (edit, mine) = view.edit();
        scene.go(edit);
        let mut theirs = 0;
        let told = during(&mut scene, (":w<CR>", "f"), |scene| {
            theirs = change.make(scene);
        });
        assert_eq!(told, REFUSED, "{case}");
        assert_eq!(first(&scene), theirs, "{case}");
        assert!(view.shows(&scene, mine), "{case}");
        // The view of a large file needs the old bytes for `:w!`.
        if view == View::Paged && change == Change::InPlace {
            continue;
        }
        scene.go(":w<CR>");
        assert_eq!(scene.editor.message(), REFUSED, "{case}");
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), "written", "{case}");
        assert_eq!(first(&scene), mine, "{case}");
    }
}

#[test]
fn a_write_gives_back_a_file_put_there_after_its_last_look() {
    for (view, change) in
        VIEWS.iter().flat_map(|view| DURING.map(|change| (*view, change)))
    {
        let case = format!("{view:?} {change:?}");
        let mut scene = view.open();
        let (edit, mine) = view.edit();
        scene.go(edit);
        let mut theirs = 0;
        let file = scene.rig.dir().join("f");
        let held = hold_swap(file.to_str().unwrap());
        let told = while_held(&mut scene, held, ":w<CR>", |scene| {
            theirs = change.make(scene);
        });
        assert_eq!(told, REFUSED, "{case}");
        assert_eq!(first(&scene), theirs, "{case}");
        assert!(view.shows(&scene, mine), "{case}");
        let names = std::fs::read_dir(scene.rig.dir()).unwrap();
        let left = names
            .filter(|name| {
                name.as_ref()
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .ends_with(b"~")
            })
            .count();
        assert_eq!(left, 0, "{case}");
    }
}

/// No row told of that change. It tells now, and the next `!` goes over it.
#[test]
fn a_forced_write_refuses_a_change_made_while_its_copy_syncs() {
    for view in VIEWS {
        let mut scene = view.open();
        let (edit, mine) = view.edit();
        scene.go(edit);
        let mut theirs = 0;
        let told = during(&mut scene, (":w!<CR>", "f"), |scene| {
            theirs = Change::Renamed.make(scene);
        });
        assert_eq!((told.as_str(), first(&scene)), (REFUSED, theirs));
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), "written", "{view:?}");
        assert_eq!(first(&scene), mine, "{view:?}");
    }
}

/// The refusal of a range counts as told, as that of the whole text does.
#[test]
fn a_forced_range_refuses_a_change_once() {
    for again in [":1,1w!<CR>", ":w!<CR>"] {
        let mut scene = View::Text.open();
        let (edit, mine) = View::Text.edit();
        scene.go(edit);
        let mut theirs = 0;
        let told = during(&mut scene, (":1,1w!<CR>", "f"), |scene| {
            theirs = Change::Renamed.make(scene);
        });
        assert_eq!((told.as_str(), first(&scene)), (REFUSED, theirs));
        scene.go(again);
        assert_eq!(scene.editor.message(), "written", "{again}");
        assert_eq!(first(&scene), mine, "{again}");
    }
}

#[test]
fn a_file_removed_while_the_copy_syncs_is_written_again() {
    for view in VIEWS {
        let mut scene = view.open();
        let (edit, mine) = view.edit();
        scene.go(edit);
        let told = during(&mut scene, (":w<CR>", "f"), |scene| {
            std::fs::remove_file(scene.rig.dir().join("f")).unwrap();
        });
        assert_eq!((told.as_str(), first(&scene)), ("written", mine));
    }
}

fn made_again(view: View, write: &str, expected: (&str, u8)) {
    let mut scene = view.open();
    scene.go(view.edit().0);
    std::fs::remove_file(scene.rig.dir().join("f")).unwrap();
    let told = during(&mut scene, (write, "f"), |scene| {
        scene.rig.file("f", b"Now\n");
    });
    assert_eq!((told.as_str(), first(&scene)), expected, "{view:?} {write}");
}

#[test]
fn a_removed_file_made_again_while_the_copy_syncs_is_kept() {
    for view in [View::Text, View::Hex] {
        made_again(view, ":w<CR>", (REFUSED, b'N'));
        made_again(view, ":w!<CR>", (REFUSED, b'N'));
    }
}

/// A text without a file, `mine` typed into it.
fn new_text(name: Option<&str>) -> Scene {
    let mut scene = View::Text.open();
    scene.host = scene.rig.utilities();
    scene.editor = Editor::new();
    let shown = one(scene.editor.clone());
    let clip = scene.rig.clipping();
    scene.tui = opened(&scene.host, shown, clip, "", name, None).unwrap();
    scene.go("imine<Esc>");
    scene
}

#[test]
fn a_new_file_is_not_written_over_one_made_while_its_copy_syncs() {
    let refused: (&str, &[u8]) = (NEW, b"theirs\n");
    let written: (&str, &[u8]) = ("written", b"mine\n");
    // A name the text was opened with, and one a text without a name gets.
    for (name, write, expected) in [
        (Some("new"), ":w<CR>", refused),
        (Some("new"), ":w!<CR>", written),
        (Some("new"), ":wa<CR>", refused),
        (None, ":w new<CR>", refused),
        (None, ":w! new<CR>", written),
    ] {
        let mut scene = new_text(name);
        let told = during(&mut scene, (write, "new"), |scene| {
            scene.rig.file("new", b"theirs\n");
        });
        let found = scene.rig.disk("new");
        assert_eq!((told.as_str(), &*found), expected, "{name:?} {write}");
        assert_eq!(scene.editor.text(), "mine\n", "{name:?} {write}");
    }
}

#[test]
fn a_write_of_every_buffer_refuses_only_the_changed_one() {
    let mut scene = View::Text.open();
    scene.go("rZ:e other<CR>rZ");
    let told = during(&mut scene, (":wa<CR>", "f"), |scene| {
        Change::Renamed.make(scene);
    });
    assert_eq!(told, REFUSED);
    assert_eq!(first(&scene), b'N');
    completed(&scene.host, &mut scene.tui, ":wa!<CR>");
    assert_eq!(first(&scene), b'Z');
    assert_eq!(scene.rig.disk("other"), b"Zther\n");
}

#[test]
fn a_write_of_every_buffer_refuses_a_new_file_made_in_that_time() {
    for (write, left) in [(":wa<CR>", "theirs\n"), (":wa!<CR>", "mine\n")] {
        let mut scene = new_text(Some("new"));
        scene.go(":split f<CR>");
        during(&mut scene, (write, "new"), |scene| {
            scene.rig.file("new", b"theirs\n");
        });
        assert_eq!(scene.rig.disk("new"), left.as_bytes(), "{write}");
    }
}
