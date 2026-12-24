//! A window behind the shared text says so, and one `:e!` leads out.

use super::{Change, KEPT, Scene, Step, View, completed, first, peer};

const VIEWS: [View; 3] = [View::Text, View::Hex, View::Paged];
pub const W12: &str = "W12: changed in another Client";
pub const OVER: &str = "written over edits elsewhere: u shows them";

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

/// Every edit made after W12 stays on the screen, and a forced save sends
/// them all as one state over that of the other Client.
fn typed_on(edits: &[&str], shown: &str) {
    for app in [false, true] {
        let scene = View::Text.open();
        if app {
            // Letters typed take another way to the draft then, and the
            // keys of a macro come over many frames: here one a frame.
            scene.editor.slice_after(0);
            let pairs = reovim_plugin_pairs::boot();
            scene.host.load("pairs", pairs.module, pairs.drivers).unwrap();
        }
        typed_in(scene, edits, shown);
    }
}

fn typed_in(mut scene: Scene, edits: &[&str], shown: &str) {
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP");
    for keys in edits {
        scene.go(keys);
        while scene.editor.waiting() {
            scene.tui.tick().unwrap();
            scene.tui.frame(80, 24).unwrap();
        }
        let said = scene.editor.message();
        assert!(said.starts_with(W12), "{edits:?} {keys}: {said}");
        assert_eq!(scene.source_byte(0), b'P', "{edits:?} {keys}");
    }
    assert_eq!(scene.editor.text(), shown, "{edits:?}");
    scene.go(":w<CR>");
    assert!(scene.editor.message().starts_with(W12), "{edits:?}");
    assert_eq!(scene.editor.text(), shown, "{edits:?}");
    scene.go(":w!<CR>");
    assert_eq!(scene.editor.message(), OVER, "{edits:?}");
    assert_eq!(scene.rig.disk("f"), shown.as_bytes(), "{edits:?}");
    scene.go("u");
    assert_eq!(scene.editor.text(), "Pou\n", "{edits:?}");
    scene.go("<C-r>");
    assert_eq!(scene.editor.text(), shown, "{edits:?}");
}

#[test]
fn edits_made_in_a_window_that_is_behind_are_all_saved_by_force() {
    typed_on(&["oone<Esc>", "otwo<Esc>", "gg0x"], "ou\none\ntwo\n");
    typed_on(&["x", "."], "u\n");
    typed_on(&["oa<CR>b<BS>c<Esc>", "yyp"], "you\na\nc\nc\n");
    typed_on(&["x", "qaA!<Esc>", "q2@a", ":s/o/0/<CR>"], "0u!!!\n");
    typed_on(&["yyp", "gg0<C-v>jIab<Esc>"], "abyou\nabyou\n");
    let keys = ["x", "A foo bar<C-w><C-w>baz<Esc>", "gi!<Esc>"];
    typed_on(&keys, "ou baz!\n");
    let keys = ["I<C-t><Esc>", "$Rab<BS><BS><Esc>", "oa b<C-u>c<Esc>"];
    typed_on(&keys, "\tyou\n\tc\n");
}

#[test]
fn a_forced_reload_drops_every_edit_made_while_behind() {
    let mut scene = View::Text.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP");
    scene.go("oone<Esc>otwo<Esc>");
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.text(), "Pou\n");
    scene.go("A!<Esc>");
    assert_eq!(scene.editor.message(), "");
    scene.go("u");
    assert_eq!(scene.editor.text(), "Pou\n");
}

/// A quit asks for them, as they are in no file and no history.
#[test]
fn a_quit_asks_for_an_edit_made_after_a_refused_undo() {
    let mut scene = View::Text.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP:w<CR>");
    scene.go("u");
    assert!(scene.editor.message().starts_with(W12));
    scene.go("x");
    scene.go(":q<CR>");
    let said = scene.editor.message();
    assert!(said.starts_with("E37"), "{said}");
    assert_eq!(scene.editor.text(), "ou\n");
}

#[test]
fn edits_made_in_a_hex_view_that_is_behind_stay_on_the_screen() {
    for view in [View::Hex, View::Paged] {
        let mut scene = view.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, &opening(view));
        let theirs = scene.source_byte(0);
        let (clean, own) =
            (":e! takes theirs", ":w! cannot keep mine, :e! drops it");
        for (keys, helps) in [
            (":w!<CR>", clean),
            ("gg010lrc", own),
            ("lrd", own),
            (":w!<CR>", own),
        ] {
            scene.go(keys);
            let row = format!("{W12}. {helps}");
            assert_eq!(scene.editor.message(), row, "{view:?} {keys}");
        }
        let shown = scene.editor.text();
        assert!(shown.starts_with("00000000: cd"), "{view:?}: {shown:.40}");
        assert_eq!(scene.source_byte(0), theirs, "{view:?}");
    }
}

/// `write` is refused once, by the row that tells of the edit elsewhere.
fn asks(scene: &mut Scene, write: &str, case: &str) {
    let disk = scene.rig.disk("f");
    assert_ne!(scene.go(write), Step::Quit(0), "{case}");
    let said = scene.editor.message();
    assert!(
        said.starts_with("W12: ") && said.contains(KEEPS),
        "{case}: {said}"
    );
    assert_eq!(scene.rig.disk("f"), disk, "{case}");
}

const KEEPS: &str = "changed in another Client. :w! keeps mine";

#[test]
fn a_forced_write_over_an_edit_not_told_asks_once() {
    for theirs in ["yyp", "yyp:w<CR>"] {
        for write in ["w!", "wq!", "x!", "wa!", "wqa!", "1w!"] {
            let case = format!("{theirs} {write}");
            let mut scene = View::Text.open();
            scene.go("rM");
            let (host, mut tui) = peer(&scene);
            completed(&host, &mut tui, theirs);
            let write = format!(":{write}<CR>");
            asks(&mut scene, &write, &case);
            let left = scene.go(&write) == Step::Quit(0);
            assert_eq!(left, write.contains('q') || write == ":x!<CR>");
            assert_eq!(scene.rig.disk("f"), b"Mou\n", "{case}");
        }
    }
}

/// W12 told of the edit before that one.
#[test]
fn a_forced_write_asks_again_after_another_edit_elsewhere() {
    let mut scene = View::Text.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP");
    scene.go("rM");
    assert!(scene.editor.message().starts_with(W12));
    completed(&host, &mut tui, "rQ");
    asks(&mut scene, ":wq!<CR>", "again");
    assert_eq!(scene.go(":wq!<CR>"), Step::Quit(0));
    assert_eq!(scene.rig.disk("f"), b"Mou\n");
}

/// `:checktime` told of the newest one, so the write goes over it at once.
#[test]
fn a_forced_write_after_checktime_does_not_ask_again() {
    let mut scene = View::Text.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "rP");
    scene.go("rM");
    completed(&host, &mut tui, "rQ");
    scene.go(":checktime<CR>");
    assert!(scene.editor.message().starts_with("W12: Warning: File"));
    scene.go(":w!<CR>");
    assert_eq!(scene.editor.message(), OVER);
    assert_eq!(scene.rig.disk("f"), b"Mou\n");
}

/// Each file is told of, and the next one writes both.
#[test]
fn a_forced_write_of_every_file_asks_for_each() {
    let mut scene = View::Text.open();
    scene.go("rM:e other<CR>rM");
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, "yyp:e other<CR>yyp");
    asks(&mut scene, ":wqa!<CR>", "every");
    assert_eq!(scene.rig.disk("other"), b"other\n");
    assert_eq!(scene.go(":wqa!<CR>"), Step::Quit(0));
    assert_eq!(scene.rig.disk("f"), b"Mou\n");
    assert_eq!(scene.rig.disk("other"), b"Mther\n");
}

/// The row after the write says that they are in the history.
#[test]
fn a_forced_save_over_an_edit_never_shown_says_so() {
    for theirs in ["rP", "rP:w<CR>"] {
        let mut scene = View::Text.open();
        let (host, mut tui) = peer(&scene);
        completed(&host, &mut tui, theirs);
        asks(&mut scene, ":w!<CR>", theirs);
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), OVER, "{theirs}");
        assert_eq!(scene.rig.disk("f"), b"you\n", "{theirs}");
        scene.go("u");
        assert_eq!(scene.editor.text(), "Pou\n", "{theirs}");
        scene.go(":w!<CR>");
        assert_eq!(scene.editor.message(), "written", "{theirs}");
    }
}

/// A write of every file ends with the names, whatever it wrote last.
#[test]
fn a_forced_save_of_every_file_names_the_one_written_over_an_edit() {
    for (theirs, row) in [
        ("", "\"f\": edits elsewhere replaced, u shows them"),
        (":e other<CR>rP", "2 files: edits elsewhere replaced, u shows them"),
    ] {
        for back in ["", ":e #<CR>"] {
            let mut scene = View::Text.open();
            scene.go(":e other<CR>:e #<CR>");
            let (host, mut tui) = peer(&scene);
            completed(&host, &mut tui, "rP");
            scene.go("rM");
            // Shown first, or it would take the new text.
            scene.go(":e other<CR>");
            completed(&host, &mut tui, theirs);
            scene.go("rM");
            scene.go(back);
            scene.go(":wa!<CR>");
            assert_eq!(scene.editor.message(), row, "{theirs} {back}");
            assert_eq!(scene.rig.disk("f"), b"Mou\n", "{theirs} {back}");
            assert_eq!(scene.rig.disk("other"), b"Mther\n", "{theirs} {back}");
        }
    }
}

/// The rows to load are of the newer text, so the window stays where it
/// is, and its row says why and what helps.
#[test]
fn rows_of_a_large_file_that_is_behind_are_loaded_by_a_forced_reload() {
    let mut scene = View::Paged.open();
    let (host, mut tui) = peer(&scene);
    completed(&host, &mut tui, &opening(View::Paged));
    scene.go(View::Paged.edit().0);
    let (shown, at) = (scene.editor.text(), scene.editor.position());
    scene.go("G");
    let said = scene.editor.message();
    assert!(said.starts_with(W12) && said.ends_with(":e! drops it"));
    assert_eq!((scene.editor.text(), scene.editor.position()), (shown, at));
    scene.go(":e!<CR>G010lrC");
    assert_eq!(scene.editor.message(), "");
    assert_ne!(scene.editor.position(), at);
}

/// The other Client dropped the text that this window still shows. Its
/// quit asks, and the text can be saved to its own file.
#[test]
fn a_forced_save_writes_a_shown_text_that_another_client_dropped() {
    let mut scene = View::Text.open();
    let (host, mut tui) = peer(&scene);
    scene.go("rM");
    completed(&host, &mut tui, ":e!<CR>:e!<CR>");
    assert_eq!(scene.source_byte(0), b'y');
    scene.go(":q<CR>");
    let said = scene.editor.message();
    assert!(said.starts_with("E37"), "{said}");
    scene.go(":w<CR>");
    let said = scene.editor.message();
    assert!(said.starts_with(W12) && said.contains(":w! keeps mine"), "{said}");
    assert_eq!(scene.rig.disk("f"), b"you\n");
    // What the other Client did is a change of the shared text too.
    scene.go(":w!<CR>");
    assert_eq!(scene.editor.message(), OVER);
    assert_eq!(scene.rig.disk("f"), b"Mou\n");
    assert_eq!(scene.source_byte(0), b'M');
    scene.go("u");
    assert_eq!(scene.editor.text(), "you\n");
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
