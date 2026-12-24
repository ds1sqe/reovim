//! A window behind the shared text says so, and one `:e!` leads out.

use super::{Change, KEPT, Scene, View, completed, first, peer};

const VIEWS: [View; 3] = [View::Text, View::Hex, View::Paged];
const W12: &str = "W12: changed in another Client";

/// The keys with which another Client opens the view and edits a byte.
fn opening(view: View) -> String {
    match view {
        View::Text => "rP".into(),
        View::Hex | View::Paged => ":mount hex<CR>10lrB".into(),
    }
}

/// Another Client goes back past the saved text with `u`. This window
/// shows that text too, so nothing is left to be shown first.
fn undone_past_the_save(view: View, disk: Option<Change>) {
    let case = format!("{view:?} {disk:?}");
    let mut scene = view.open();
    let before = first(&scene);
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, &opening(view));
    scene.go(":e<CR>");
    completed(&host, &mut tui, ":w<CR>u");
    scene.go(":e<CR>");
    assert!(view.shows(&scene, before), "{case}");
    assert_eq!(scene.editor.message(), KEPT, "{case}");
    if let Some(change) = disk {
        change.make(&scene);
    }
    let saved = first(&scene);
    assert_ne!(saved, before, "{case}");
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), "", "{case}");
    assert!(view.shows(&scene, saved), "{case}: {}", scene.editor.text());
}

#[test]
fn one_forced_reload_loads_a_file_another_client_undid_past() {
    for view in VIEWS {
        for disk in [None, Some(Change::Renamed)] {
            undone_past_the_save(view, disk);
        }
    }
}

#[test]
fn one_forced_reload_loads_a_file_another_client_loaded_and_undid() {
    for view in [View::Text, View::Hex] {
        let mut scene = view.open();
        let before = first(&scene);
        let (host, mut tui) = peer(&scene);
        let theirs = Change::Renamed.make(&scene);
        completed(&host, &mut tui, ":e<CR>u");
        assert_eq!(scene.source_byte(0), before, "{view:?}");
        scene.go(":e<CR>");
        assert_eq!(scene.editor.message(), KEPT, "{view:?}");
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert!(view.shows(&scene, theirs), "{view:?}");
    }
}

#[test]
fn one_forced_reload_drops_a_refused_edit_for_the_file_on_disk() {
    for view in VIEWS {
        let mut scene = view.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &format!("{}:w<CR>", opening(view)));
        scene.go(view.edit().0);
        assert!(scene.editor.message().starts_with(W12), "{view:?}");
        let theirs = Change::Renamed.make(&scene);
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert!(view.shows(&scene, theirs), "{view:?}");
    }
}

#[test]
fn an_edit_after_a_refused_save_says_at_once_that_it_is_not_sent() {
    for view in VIEWS {
        let mut scene = view.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &opening(view));
        let theirs = scene.source_byte(0);
        scene.go(":w<CR>");
        assert!(scene.editor.message().starts_with(W12), "{view:?}");
        scene.go(view.edit().0);
        let said = scene.editor.message();
        assert!(said.starts_with(W12), "{view:?}: {said}");
        assert_eq!(scene.source_byte(0), theirs, "{view:?}");
        // Once: the next key clears the row and it stays clear.
        scene.go("l");
        assert_eq!(scene.editor.message(), "", "{view:?}");
    }
}

#[test]
fn a_window_no_longer_behind_sends_its_edits_again() {
    for view in VIEWS {
        let mut scene = view.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &opening(view));
        scene.go(":w<CR>");
        assert!(scene.editor.message().starts_with(W12), "{view:?}");
        completed(&host, &mut tui, "u");
        let (edit, mine) = view.edit();
        scene.go(edit);
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert_eq!(scene.source_byte(0), mine, "{view:?}");
    }
}

/// The other Client dropped or saved what this window shows: its own
/// text is not unsaved any more, and no word says that it was kept.
fn settled(view: View, settles: &str) {
    let mut scene = view.open();
    let (host, mut tui) = peer(&scene);
    if view != View::Text {
        completed(&host, &mut tui, ":mount hex<CR>");
    }
    scene.go(view.edit().0);
    completed(&host, &mut tui, settles);
    let saved = first(&scene);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), "", "{view:?} {settles}");
    assert!(view.shows(&scene, saved), "{view:?} {settles}");
}

#[test]
fn one_forced_reload_after_the_other_client_settled_the_edit_is_silent() {
    for view in VIEWS {
        settled(view, ":e!<CR>:e!<CR>");
        settled(view, ":e!<CR>:w<CR>");
    }
}

/// An undo was refused, and then the other Client came back to the text
/// this window shows and the disk has.
#[test]
fn a_forced_reload_of_the_same_text_lets_the_window_edit_again() {
    for view in VIEWS {
        let mut scene = view.open();
        let (edit, mine) = view.edit();
        scene.go(&format!("{edit}:w<CR>"));
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &opening(view));
        scene.go("u");
        assert!(scene.editor.message().starts_with(W12), "{view:?}");
        completed(&host, &mut tui, "u");
        scene.go(":e!<CR>");
        assert!(view.shows(&scene, mine), "{view:?}");
        scene.go(if view == View::Text { "0rQ" } else { "010lrC" });
        assert_eq!(scene.editor.message(), "", "{view:?}");
        let now = if view == View::Text { b'Q' } else { 0xc0 | mine & 15 };
        assert_eq!(scene.source_byte(0), now, "{view:?}");
    }
}

/// The same with an edit that is not saved: the file is loaded over it.
#[test]
fn a_forced_reload_after_a_refused_undo_drops_an_unsaved_edit() {
    for view in VIEWS {
        let mut scene = view.open();
        let saved = first(&scene);
        scene.go(view.edit().0);
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &opening(view));
        scene.go("u");
        assert!(scene.editor.message().starts_with(W12), "{view:?}");
        completed(&host, &mut tui, "u");
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert!(view.shows(&scene, saved), "{view:?}");
    }
}

/// The other Client saved an edit of its own and went back to the text
/// of this window, which never asked with `:e`.
#[test]
fn the_first_forced_reload_loads_what_was_saved_past_this_window() {
    for view in VIEWS {
        let mut scene = view.open();
        scene.go(view.edit().0);
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &format!("{}:w<CR>u", opening(view)));
        let saved = first(&scene);
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert!(view.shows(&scene, saved), "{view:?}");
    }
}

/// A file over 64 MiB in a text window, which shows only its size.
fn large_text(change: fn(&std::path::Path), reload: &str) {
    let name = std::thread::current().name().unwrap().to_owned();
    let mut scene = Scene::sized(&name, 68_000_000, false);
    change(&scene.rig.dir().join("f"));
    scene.go(reload);
    assert_eq!(scene.editor.message(), "", "{reload}");
    let shown = scene.editor.text();
    assert_eq!(shown, "8 bytes; mount a view to inspect\n", "{reload}");
    scene.go(":mount hex<CR>");
    let shown = scene.editor.text();
    assert!(shown.starts_with("00000000: 310a 320a"), "{reload}: {shown}");
}

#[test]
fn a_large_text_cut_by_another_program_is_loaded() {
    const LINES: &str = "1\n2\n3\n4\n";
    for reload in [":e<CR>", ":e!<CR>"] {
        large_text(|file| std::fs::write(file, LINES).unwrap(), reload);
        let renamed = |file: &std::path::Path| {
            let new = file.with_extension("new");
            std::fs::write(&new, LINES).unwrap();
            std::fs::rename(new, file).unwrap();
        };
        large_text(renamed, reload);
    }
}
