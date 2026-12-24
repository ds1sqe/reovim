//! A file that another program changes under a text or mounted view.

use super::{
    Editor, Host, Rc, Scene, Step, Tui, completed, one, opened, peer_edit,
    stale_view,
};
use reovim_rig::{save_state, typed};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::Path;

#[path = "behind.rs"]
mod behind;
#[path = "kept.rs"]
mod kept;
#[path = "looking.rs"]
mod looking;
#[path = "lost.rs"]
mod lost_file;
#[path = "syncing.rs"]
mod syncing;
#[path = "theirs.rs"]
mod theirs;
#[path = "told.rs"]
mod told;
#[path = "undone.rs"]
mod undone;
mod unmounted;

#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Text,
    Hex,
    Paged,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    InPlace,
    Renamed,
    SameBytes,
    Touched,
}

const CHANGES: [Change; 4] =
    [Change::InPlace, Change::Renamed, Change::SameBytes, Change::Touched];
const REFUSED: &str = "\"f\" WARNING: The file has been changed since \
                       reading it!!! (add ! to override)";
const LOST: &str = "W12: changed on disk, edits cannot be saved. \
                    :e! drops them: \"f\"";
const LOST_CLEAN: &str = "W12: changed on disk. :e! loads it: \"f\"";
const KEPT: &str = "W12: unsaved edits elsewhere: :e! drops them";

impl View {
    fn open(self) -> Scene {
        // One directory a test: they run beside each other.
        let thread = std::thread::current();
        let name = thread.name().unwrap();
        let mut scene = match self {
            // Little over the 64 MiB from which a file is paged: every
            // save writes all of it.
            Self::Paged => Scene::sized(name, 68_000_000, false),
            Self::Text | Self::Hex => Scene::text(name),
        };
        if self != Self::Text {
            scene.go(":mount hex<CR>");
        }
        scene
    }

    /// One edit of the first byte, and that byte on disk once saved.
    const fn edit(self) -> (&'static str, u8) {
        match self {
            Self::Text => ("rZ", b'Z'),
            Self::Hex => ("10lrA", 0xa9),
            Self::Paged => ("10lrA", 0xa0),
        }
    }

    /// What the view shows of a file that begins with `byte`.
    fn shows(self, scene: &Scene, byte: u8) -> bool {
        let text = scene.editor.text();
        match self {
            Self::Text => text.as_bytes()[0] == byte,
            Self::Hex | Self::Paged => {
                text.starts_with(&format!("00000000: {byte:02x}"))
            }
        }
    }
}

fn put(path: &Path, byte: u8) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.write_all_at(&[byte], 0).unwrap();
}

fn first(scene: &Scene) -> u8 {
    let mut byte = [0];
    let file = std::fs::File::open(scene.rig.dir().join("f")).unwrap();
    file.read_exact_at(&mut byte, 0).unwrap();
    byte[0]
}

impl Change {
    /// Change `f` as another program would; the byte it then begins with.
    fn make(self, scene: &Scene) -> u8 {
        let (file, new) =
            (scene.rig.dir().join("f"), scene.rig.dir().join("n"));
        let byte = if self == Self::Renamed { b'N' } else { first(scene) };
        match self {
            Self::InPlace => put(&file, b'N'),
            Self::Renamed | Self::SameBytes => {
                std::fs::copy(&file, &new).unwrap();
                put(&new, byte);
                std::fs::rename(new, file).unwrap();
            }
            Self::Touched => {
                let file = std::fs::File::options().write(true).open(file);
                let later = std::time::SystemTime::now()
                    + std::time::Duration::from_secs(2);
                let times = std::fs::FileTimes::new()
                    .set_accessed(later)
                    .set_modified(later);
                file.unwrap().set_times(times).unwrap();
            }
        }
        first(scene)
    }
}

/// A large file changed in place has lost the bytes the view still needs.
/// After an own save the view reads the file that save replaced.
fn lost(view: View, change: Change, saved: bool) -> bool {
    view == View::Paged
        && !saved
        && matches!(change, Change::InPlace | Change::Touched)
}

fn refused(view: View, change: Change, setup: &str, write: &str) {
    let mut scene = view.open();
    let case = format!("{view:?} {change:?} {setup:?} {write}");
    scene.go(setup);
    let shown = if setup.is_empty() { first(&scene) } else { view.edit().1 };
    let theirs = change.make(&scene);
    assert_ne!(scene.go(&format!("{write}<CR>")), Step::Quit(0), "{case}");
    let expected = match lost(view, change, setup.contains(":w")) {
        true if setup.is_empty() => LOST_CLEAN,
        true => LOST,
        false => REFUSED,
    };
    assert_eq!(scene.editor.message(), expected, "{case}");
    assert_eq!(first(&scene), theirs, "{case}");
    assert!(view.shows(&scene, shown), "{case}: {}", scene.editor.text());
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), "", "{case}");
    assert!(view.shows(&scene, theirs), "{case}: {}", scene.editor.text());
    // One large save shows it for the others.
    if view == View::Paged && (change != Change::Renamed || write != ":wq") {
        return;
    }
    scene.go(if view == View::Text { "0rY:w<CR>" } else { "010lrB:w<CR>" });
    assert_eq!(scene.editor.message(), "written", "{case}");
    assert_ne!(first(&scene), theirs, "{case}");
}

fn refuses(view: View) {
    let edit = view.edit().0;
    let saved = format!("{edit}:w<CR>");
    for change in CHANGES {
        for setup in ["", edit] {
            refused(view, change, setup, ":w");
        }
        if view != View::Paged || change != Change::SameBytes {
            refused(view, change, &saved, ":w");
        }
        refused(view, change, edit, ":wq");
        if view != View::Paged {
            refused(view, change, edit, ":wa");
        }
    }
}

#[test]
fn a_text_write_refuses_a_file_changed_outside() {
    refuses(View::Text);
}

#[test]
fn a_hex_write_refuses_a_file_changed_outside() {
    refuses(View::Hex);
}

#[test]
fn a_paged_hex_write_refuses_a_file_changed_outside() {
    refuses(View::Paged);
}

fn forced(view: View, change: Change) {
    let mut scene = view.open();
    let (edit, mine) = view.edit();
    scene.go(edit);
    let theirs = change.make(&scene);
    scene.go(":w<CR>:w!<CR>");
    let gone = lost(view, change, false);
    let expected = if gone { (LOST, theirs) } else { ("written", mine) };
    let message = scene.editor.message();
    let found = (message.as_str(), first(&scene));
    assert_eq!(found, expected, "{view:?} {change:?}");
    assert!(view.shows(&scene, mine), "{view:?} {change:?}");
}

#[test]
fn a_forced_write_puts_the_draft_over_an_outside_change() {
    for view in [View::Text, View::Hex, View::Paged] {
        for change in CHANGES {
            forced(view, change);
        }
    }
}

#[test]
fn a_removed_file_is_written_again_and_a_new_mode_is_no_change() {
    for view in [View::Text, View::Hex, View::Paged] {
        let (edit, mine) = view.edit();
        let mut scene = view.open();
        let file = scene.rig.dir().join("f");
        scene.go(edit);
        std::fs::remove_file(&file).unwrap();
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "\"f\": file gone", "{view:?}");
        assert!(view.shows(&scene, mine), "{view:?}");
        scene.go(":w<CR>");
        assert_eq!(first(&scene), mine, "{view:?}");
        let mode = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&file, mode).unwrap();
        scene.go("u:w<CR>");
        assert_eq!(scene.editor.message(), "written", "{view:?}");
        assert_ne!(first(&scene), mine, "{view:?}");
    }
}

#[test]
fn own_saves_in_a_row_and_from_two_windows_are_no_outside_change() {
    for view in [View::Text, View::Hex, View::Paged] {
        let mut scene = view.open();
        let keys = [view.edit().0, "", "u", "<C-w>v", "<C-r>", "<C-w>wu"];
        let count = if view == View::Paged { 3 } else { keys.len() };
        for keys in &keys[..count] {
            scene.go(&format!("{keys}:w<CR>"));
            assert_eq!(scene.editor.message(), "written", "{view:?} {keys}");
        }
    }
}

#[test]
fn a_hex_view_and_the_text_below_it_share_one_guard() {
    let mut scene = View::Text.open();
    scene.go("rZ:mount hex<CR>:w<CR>:umount<CR>");
    scene.go("rY:w<CR>");
    assert_eq!(scene.editor.message(), "written");
    Change::Renamed.make(&scene);
    scene.go(":mount hex<CR>:w<CR>");
    assert_eq!(scene.editor.message(), REFUSED);
    scene.go(":umount<CR>:w<CR>");
    assert_eq!(scene.editor.message(), REFUSED);
    assert_eq!(first(&scene), b'N');
    // The view takes the new file for the text below it too.
    scene.go(":mount hex<CR>:e!<CR>:umount<CR>");
    assert_eq!(scene.editor.text(), "Nou\n");
}

#[test]
fn a_large_save_refuses_a_change_made_while_it_runs() {
    // The save goes on reading the file that was moved over, so only the
    // look before the seal can see this change.
    let mut scene = View::Paged.open();
    scene.go("10lrA");
    let sequence = save_state(&scene.host).unwrap().sequence;
    typed(&mut scene.tui, ":w<CR>");
    assert_eq!(save_state(&scene.host).unwrap().phase, "running");
    let theirs = Change::Renamed.make(&scene);
    reovim_rig::finish_write_since(&scene.host, &mut scene.tui, sequence);
    assert_eq!(save_state(&scene.host).unwrap().phase, "failed");
    assert_eq!(scene.editor.message(), REFUSED);
    assert_eq!(first(&scene), theirs);
}

#[test]
fn reloading_a_view_keeps_the_place_and_guards_edits() {
    for view in [View::Hex, View::Paged] {
        let mut scene = view.open();
        scene.go(view.edit().0);
        scene.go(":e<CR>");
        assert!(scene.editor.message().starts_with("E37:"), "{view:?}");
        assert!(view.shows(&scene, view.edit().1));
        scene.go(":e!<CR>");
        assert!(!view.shows(&scene, view.edit().1), "{view:?}");
        let theirs = Change::Renamed.make(&scene);
        scene.go(":e<CR>");
        assert!(view.shows(&scene, theirs), "{view:?}");
    }
    let mut scene = View::Hex.open();
    scene.rig.file("n", &[b'x'; 400]);
    std::fs::rename(scene.rig.dir().join("n"), scene.rig.dir().join("f"))
        .unwrap();
    scene.go(":e<CR>20G");
    std::fs::write(scene.rig.dir().join("f"), [b'y'; 480]).unwrap();
    scene.go(":e<CR>");
    let frame = scene.tui.frame(80, 24).unwrap();
    assert!(frame.status.contains("20:1"), "{}", frame.status);
    let mut scene = View::Paged.open();
    scene.go("3125001G");
    let line = scene.editor.text().lines().next().unwrap().to_owned();
    Change::InPlace.make(&scene);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.text().lines().next().unwrap(), line);
    let frame = scene.tui.frame(80, 24).unwrap();
    assert!(frame.status.contains("3125001:"), "{}", frame.status);
    scene.go("gg");
    assert!(View::Paged.shows(&scene, b'N'));
}

#[test]
fn a_row_range_of_a_view_is_never_written_over_the_file() {
    for view in [View::Hex, View::Paged] {
        let mut scene = view.open();
        let before = first(&scene);
        scene.go(":1w!<CR>");
        assert!(scene.editor.message().ends_with("Unsupported"), "{view:?}");
        assert_eq!(first(&scene), before);
    }
}

#[test]
fn a_peer_edit_and_an_outside_change_can_both_be_taken() {
    let mut scene = View::Hex.open();
    let _peer = peer_edit(&scene);
    let theirs = Change::Renamed.make(&scene);
    scene.go("10lrA:e!<CR>");
    assert!(View::Hex.shows(&scene, 0x7b), "{}", scene.editor.text());
    scene.go(":e<CR>");
    assert!(View::Hex.shows(&scene, 0x7b), "{}", scene.editor.text());
    scene.go(":e!<CR>");
    assert!(View::Hex.shows(&scene, theirs), "{}", scene.editor.text());
}

#[test]
fn a_large_file_that_cannot_be_read_on_is_loaded_over_any_edit() {
    let mut scene = View::Paged.open();
    scene.go("10lrA");
    assert!(View::Paged.shows(&scene, 0xa0), "{}", scene.editor.message());
    let _peer = peer_edit(&scene);
    let theirs = Change::InPlace.make(&scene);
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), LOST);
    scene.go(":e<CR>");
    assert!(scene.editor.message().starts_with("E37"));
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), KEPT);
    scene.go(":e!<CR>");
    assert!(View::Paged.shows(&scene, theirs), "{}", scene.editor.message());
}

#[test]
fn a_reload_never_drops_an_edit_on_its_way() {
    let mut scene = View::Hex.open();
    let theirs = Change::Renamed.make(&scene);
    let host = scene.host.clone();
    let scope = host.wire().frame_scope();
    scene.rig.hold_flush(true);
    typed(&mut scene.tui, "10lrA:e!<CR>");
    assert_eq!(
        scene.editor.message(),
        "Cannot discard while a flush or save is pending"
    );
    drop(scope);
    scene.rig.hold_flush(false);
    for _ in 0..32 {
        host.poll_owned();
        host.serve();
        scene.tui.tick().unwrap();
        scene.tui.frame(80, 24).unwrap();
    }
    scene.go(":e!<CR>");
    assert!(View::Hex.shows(&scene, theirs), "{}", scene.editor.message());
}

#[test]
fn stale_paged_view_offers_reload() {
    let mut scene = Scene::large("stale-paged");
    let _peer = stale_view(&mut scene);
    scene.go(":e!<CR>");
    assert!(View::Paged.shows(&scene, 0x0b));
    scene.go(":w<CR>");
    assert_eq!(
        scene.editor.message(),
        "written, with another Client's changes"
    );
}

/// Another Client with the same file open.
pub fn peer(scene: &Scene) -> (Rc<Host>, Tui) {
    let host = scene.rig.utilities();
    let mut tui = opened(
        &host,
        one(Editor::new()),
        scene.rig.clipping(),
        "",
        Some("f"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    (host, tui)
}

/// Reload a view after a peer changed the Buffer; the file is the peer's.
fn behind(view: View, below: bool, saved: bool, reload: &str) {
    let case = format!("{view:?} text {below} saved {saved} {reload}");
    let mut scene = view.open();
    let (host, mut tui) = peer(&scene);
    let edit = if below { "rB" } else { ":mount hex<CR>11lrB" };
    let write = if saved { ":w<CR>" } else { "" };
    completed(&host, &mut tui, &format!("{edit}{write}"));
    let theirs = scene.source_byte(0);
    assert!(!view.shows(&scene, theirs), "{case}");
    scene.go(&format!("{reload}<CR>"));
    assert!(view.shows(&scene, theirs), "{case}: {}", scene.editor.text());
    let told = if saved { "" } else { KEPT };
    assert_eq!(scene.editor.message(), told, "{case}");
    // An edit on top of theirs is current again.
    let (edit, _) = view.edit();
    scene.go(edit);
    assert_eq!(scene.editor.message(), "", "{case}");
    assert_ne!(scene.source_byte(0), theirs, "{case}");
}

#[test]
fn a_view_behind_another_client_loads_its_text() {
    for (view, below, saved) in [
        (View::Hex, false, false),
        (View::Hex, false, true),
        (View::Hex, true, false),
        (View::Hex, true, true),
        (View::Paged, false, false),
        (View::Paged, false, true),
    ] {
        behind(view, below, saved, ":e");
        behind(view, below, saved, ":e!");
    }
}

#[test]
fn a_plain_reload_keeps_own_edits_behind_another_client() {
    for (view, edit, reload) in [
        (View::Hex, "10lrA:e<CR>", ""),
        (View::Hex, "10lrA", ":e<CR>"),
        (View::Paged, "10lrA:e<CR>", ""),
        (View::Paged, "10lrA", ":e<CR>"),
    ] {
        let case = format!("{view:?} {edit} {reload}");
        let mut scene = view.open();
        let _peer = peer_edit(&scene);
        let theirs = scene.source_byte(0);
        scene.go(edit);
        scene.go(reload);
        // The row shows the typed digit until the edit is accepted.
        let row = scene.editor.text();
        assert!(row.starts_with("00000000: A"), "{case}: {row}");
        assert_eq!(scene.source_byte(0), theirs, "{case}");
        scene.go(":e!<CR>");
        assert!(view.shows(&scene, theirs), "{case}");
    }
}

#[test]
fn a_view_behind_another_client_loads_a_file_changed_since() {
    for (view, saved, reload) in [
        (View::Hex, true, ":e"),
        (View::Hex, true, ":e!"),
        (View::Hex, false, ":e"),
        (View::Hex, false, ":e!"),
        (View::Paged, true, ":e"),
        (View::Paged, false, ":e!"),
    ] {
        let case = format!("{view:?} saved {saved} {reload}");
        let mut scene = view.open();
        let (host, mut tui) = peer_edit(&scene);
        if saved {
            completed(&host, &mut tui, ":w<CR>");
        }
        let edited = scene.source_byte(0);
        let theirs = Change::Renamed.make(&scene);
        scene.go(&format!("{reload}<CR>"));
        let told = if saved { "" } else { KEPT };
        assert_eq!(scene.editor.message(), told, "{case}");
        if !saved {
            // Edits nobody has saved are shown first, then dropped by !.
            assert!(view.shows(&scene, edited), "{case}");
            scene.go(":e<CR>");
            assert_eq!(scene.editor.message(), KEPT, "{case}");
            scene.go(":e!<CR>");
        }
        assert!(view.shows(&scene, theirs), "{case}");
    }
}

#[test]
fn a_view_behind_another_client_is_loaded_by_a_split_and_a_look() {
    for way in [":split", ":vsplit", ":checktime"] {
        let mut scene = View::Hex.open();
        let _peer = peer_edit(&scene);
        let theirs = scene.source_byte(0);
        scene.go(&format!("{way}<CR>"));
        assert!(View::Hex.shows(&scene, theirs), "{way}");
        let mut scene = View::Hex.open();
        let _peer = peer_edit(&scene);
        scene.go(&format!("10lrA{way}<CR>"));
        assert!(scene.editor.text().starts_with("00000000: A"), "{way}");
        assert!(scene.editor.message().starts_with("W12"), "{way}");
    }
}
