//! `:e` and `:e!` while another Client has unsaved edits of the file.

use super::{
    Change, Host, KEPT, LOST, LOST_CLEAN, Rc, Scene, Tui, View, completed, peer,
};

const VIEWS: [View; 3] = [View::Text, View::Hex, View::Paged];

/// Another Client that edits the third byte; the first stays for us.
fn editing(scene: &Scene, view: View) -> (Rc<Host>, Tui) {
    let (host, mut tui) = peer(scene);
    let keys = if view == View::Text { "lrP" } else { ":mount hex<CR>11lrB" };
    completed(&host, &mut tui, keys);
    (host, tui)
}

/// The start of the first row with that edit, and without.
const fn rows(view: View) -> (&'static str, &'static str) {
    match view {
        View::Text => ("yPu", "you"),
        View::Hex => ("00000000: 7b", "00000000: 79"),
        View::Paged => ("00000000: 0b", "00000000: 00"),
    }
}

fn step(scene: &mut Scene, keys: &str, row: &str, line: &str, case: &str) {
    scene.go(keys);
    let (text, said) = (scene.editor.text(), scene.editor.message());
    assert!(text.starts_with(row), "{case} {keys}: {text:.40}");
    assert_eq!(said, line, "{case} {keys}");
}

/// How often the other Clients were told that their edits are gone.
fn told(scene: &Scene) -> usize {
    let ctx = scene.host.own();
    let bytes = reovim_sdk::ops::bytes(&ctx, scene.rd("/sys/log")).unwrap();
    let line = b"\"f\" loaded again: unsaved edits dropped";
    reovim_sdk::log::parse(&bytes)
        .iter()
        .filter(|entry| entry.level == 4 && entry.bytes == line)
        .count()
}

fn past(view: View, own: bool, changed: bool) {
    let case = format!("{view:?} own {own} changed {changed}");
    let (theirs, before) = rows(view);
    let mut scene = view.open();
    let (host, mut tui) = editing(&scene, view);
    if own {
        scene.go(view.edit().0);
        let mine = scene.editor.text();
        for _ in 0..3 {
            scene.go(":e<CR>");
            assert_eq!(scene.editor.text(), mine, "{case}");
            let said = scene.editor.message();
            assert!(said.starts_with("W12: changed in another"), "{case}");
        }
    }
    if changed {
        Change::Renamed.make(&scene);
    }
    if !own {
        for _ in 0..3 {
            step(&mut scene, ":e<CR>", theirs, KEPT, &case);
        }
        // The other Client goes on, so there is more to see first.
        let more = if view == View::Text { "A!<Esc>" } else { "hrC" };
        completed(&host, &mut tui, more);
    }
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), KEPT, "{case}");
    assert_eq!(told(&scene), 0, "{case}");
    let disk = if !changed {
        before
    } else if view == View::Text {
        "Nou"
    } else {
        "00000000: 4e"
    };
    for _ in 0..2 {
        step(&mut scene, ":e!<CR>", disk, "", &case);
    }
    assert_eq!(told(&scene), 1, "{case}");
    completed(&host, &mut tui, if view == View::Text { "x" } else { "rD" });
    let row = tui.frame(80, 24).unwrap().status;
    assert!(row.contains("W12: changed"), "{case}: {row}");
}

#[test]
fn a_forced_reload_shows_unsaved_edits_of_another_client_before_the_file() {
    for view in VIEWS {
        for (own, changed) in
            [(false, true), (true, true), (false, false), (true, false)]
        {
            past(view, own, changed);
        }
    }
}

#[test]
fn a_file_opened_with_edits_of_another_client_says_so_at_the_reload() {
    for view in [View::Text, View::Hex] {
        for keys in [":e<CR>", &format!("{}:e!<CR>", view.edit().0)] {
            opened_with_theirs(view, keys);
        }
    }
}

fn opened_with_theirs(view: View, keys: &str) {
    let case = format!("{view:?} {keys}");
    let (theirs, before) = rows(view);
    let scene = view.open();
    let _peer = editing(&scene, view);
    let (host, mut tui) = peer(&scene);
    if view == View::Hex {
        completed(&host, &mut tui, ":mount hex<CR>");
    }
    completed(&host, &mut tui, keys);
    let frame = tui.frame(120, 24).unwrap();
    assert!(frame.lines[0].starts_with(theirs), "{case}: {frame:?}");
    assert!(frame.status.trim_end().ends_with(KEPT), "{case}: {frame:?}");
    completed(&host, &mut tui, ":e!<CR>");
    let frame = tui.frame(120, 24).unwrap();
    assert!(frame.lines[0].starts_with(before), "{case}: {frame:?}");
}

fn taken_back(view: View, reload: &str, changed: bool) {
    let case = format!("{view:?} {reload} {changed}");
    let (theirs, before) = rows(view);
    let mut scene = view.open();
    let (host, mut tui) = editing(&scene, view);
    step(&mut scene, ":e<CR>", theirs, KEPT, &case);
    completed(&host, &mut tui, "u");
    if changed {
        Change::Renamed.make(&scene);
    }
    let disk = match (changed, view) {
        (false, _) => before,
        (true, View::Text) => "Nou",
        (true, _) => "00000000: 4e",
    };
    step(&mut scene, reload, disk, "", &case);
    assert_eq!(told(&scene), 0, "{case}");
}

#[test]
fn edits_that_another_client_took_back_need_no_second_reload() {
    for view in VIEWS {
        for reload in [":e<CR>", ":e!<CR>"] {
            taken_back(view, reload, false);
            taken_back(view, reload, true);
        }
    }
}

#[test]
fn edits_made_after_the_words_are_shown_before_a_large_file_that_is_gone() {
    let mut scene = View::Paged.open();
    let (host, mut tui) = editing(&scene, View::Paged);
    scene.go(":e<CR>");
    assert_eq!(scene.editor.message(), KEPT);
    completed(&host, &mut tui, "hrC");
    let theirs = Change::InPlace.make(&scene);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), KEPT);
    assert_eq!(told(&scene), 0);
    scene.go(":e!<CR>");
    assert_eq!((scene.editor.message().as_str(), told(&scene)), ("", 1));
    assert!(View::Paged.shows(&scene, theirs));
}

#[test]
fn edits_made_after_the_warning_go_before_theirs() {
    for view in VIEWS {
        let (theirs, before) = rows(view);
        let mut scene = view.open();
        let _peer = editing(&scene, view);
        let case = format!("{view:?}");
        step(&mut scene, ":e<CR>", theirs, KEPT, &case);
        for _ in 0..2 {
            scene.go("0");
            scene.go(view.edit().0);
            let mine = scene.editor.text();
            scene.go(":e<CR>");
            assert!(scene.editor.message().starts_with("E37"), "{case}");
            assert_eq!(scene.editor.text(), mine, "{case}");
            step(&mut scene, ":e!<CR>", theirs, KEPT, &case);
            assert_eq!(told(&scene), 0, "{case}");
        }
        step(&mut scene, ":e!<CR>", before, "", &case);
        assert_eq!(told(&scene), 1, "{case}");
    }
}

#[test]
fn a_forced_quit_after_a_plain_reload_leaves_theirs_in_place() {
    for view in [View::Text, View::Hex] {
        let (theirs, _) = rows(view);
        let mut scene = view.open();
        let (_host, mut tui) = editing(&scene, view);
        let case = format!("{view:?}");
        step(&mut scene, ":e<CR>", theirs, KEPT, &case);
        scene.go(view.edit().0);
        scene.go(":q!<CR>");
        let frame = tui.frame(120, 24).unwrap();
        assert!(frame.lines[0].starts_with(theirs), "{case}: {frame:?}");
        let (host, mut late) = peer(&scene);
        if view == View::Hex {
            completed(&host, &mut late, ":mount hex<CR>");
        }
        let frame = late.frame(120, 24).unwrap();
        assert!(frame.lines[0].starts_with(theirs), "{case}: {frame:?}");
    }
}

#[test]
fn own_edits_are_not_called_theirs_once_theirs_are_gone() {
    for view in VIEWS {
        for gone in [":e!<CR>", "u"] {
            let case = format!("{view:?} {gone}");
            let (theirs, before) = rows(view);
            let mut scene = view.open();
            let _peer = editing(&scene, view);
            step(&mut scene, ":e<CR>", theirs, KEPT, &case);
            scene.go(gone);
            let dropped = told(&scene);
            scene.go(view.edit().0);
            step(&mut scene, ":e!<CR>", before, "", &case);
            let again = told(&scene);
            assert_eq!(dropped, again, "{case}");
        }
    }
}

#[test]
fn edits_of_another_client_after_its_save_are_shown_by_a_plain_reload() {
    for view in VIEWS {
        let mut scene = view.open();
        let (host, mut tui) = editing(&scene, view);
        let edit = if view == View::Text { "rQ" } else { "hrC" };
        completed(&host, &mut tui, &format!(":w<CR>{edit}"));
        scene.go(":e<CR>");
        assert_eq!(scene.editor.message(), KEPT, "{view:?}");
        let row = match view {
            View::Text => "yQu",
            View::Hex => "00000000: cb6f",
            View::Paged => "00000000: cb00",
        };
        let text = scene.editor.text().to_lowercase();
        assert!(text.starts_with(&row.to_lowercase()), "{text:.40}");
    }
}

#[test]
fn own_edits_that_another_client_saved_are_no_longer_own() {
    for warned in [false, true] {
        let mut scene = View::Text.open();
        let (host, mut tui) = peer(&scene);
        if warned {
            completed(&host, &mut tui, "lrP");
            step(&mut scene, ":e<CR>", "yPu", KEPT, "warned");
        }
        scene.go("rZ");
        completed(&host, &mut tui, ":e!<CR>:w<CR>$rQ");
        for _ in 0..2 {
            scene.go(":e<CR>");
            assert_eq!(scene.editor.message(), KEPT, "{warned}");
            assert!(scene.editor.text().contains('Q'), "{warned}");
        }
        // Only edits made since the save are dropped.
        let kept = scene.editor.text().replace('Q', "u");
        step(&mut scene, ":e!<CR>", &kept, "", "warned");
        assert_eq!(told(&scene), 1);
    }
}

#[test]
fn own_edits_below_a_view_are_not_called_theirs() {
    let mut scene = View::Text.open();
    scene.go("rZ:mount hex<CR>:e!<CR>");
    assert_eq!(scene.editor.message(), "");
    scene.go("10lrA:umount<CR>:e!<CR>");
    assert_eq!(scene.editor.message(), "");
    assert_eq!(scene.editor.text(), "you\n");
}

#[test]
fn their_edits_of_a_large_file_that_is_gone_are_named_first() {
    for keys in [":e<CR>", ":e!<CR>"] {
        let mut scene = View::Paged.open();
        let _peer = editing(&scene, View::Paged);
        let theirs = Change::InPlace.make(&scene);
        scene.go(":w<CR>");
        assert_eq!(scene.editor.message(), LOST_CLEAN);
        scene.go(keys);
        assert_eq!(scene.editor.message(), KEPT, "{keys}");
        assert!(!View::Paged.shows(&scene, theirs), "{keys}");
        scene.go(":e!<CR>");
        assert_eq!(scene.editor.message(), "", "{keys}");
        assert!(View::Paged.shows(&scene, theirs), "{keys}");
    }
}

/// Their text cannot be shown again then, so nothing starts over.
#[test]
fn own_edits_of_a_large_file_that_is_gone_do_not_hold_up_the_reload() {
    let mut scene = View::Paged.open();
    let _peer = editing(&scene, View::Paged);
    scene.go(":e<CR>");
    assert_eq!(scene.editor.message(), KEPT);
    scene.go(View::Paged.edit().0);
    let disk = Change::InPlace.make(&scene);
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), LOST);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), "");
    assert!(View::Paged.shows(&scene, disk));
}

/// `:e` still drops no edit made on top of what went.
fn kept_on_top(view: View, refused: bool) {
    let case = format!("{view:?} {refused}");
    let mut scene = view.open();
    let (host, mut tui) = editing(&scene, view);
    step(&mut scene, ":e<CR>", rows(view).0, KEPT, &case);
    let words = if refused {
        completed(&host, &mut tui, "u");
        scene.go(view.edit().0);
        "W12: changed in another"
    } else {
        scene.go(view.edit().0);
        completed(&host, &mut tui, ":e!<CR>uu");
        "E37"
    };
    let mine = scene.editor.text();
    scene.go(":e<CR>");
    let said = scene.editor.message();
    assert!(said.starts_with(words), "{case}: {said}");
    assert_eq!(scene.editor.text(), mine, "{case}");
}

#[test]
fn own_edits_stay_when_another_client_took_its_own_back() {
    for view in VIEWS {
        kept_on_top(view, true);
        kept_on_top(view, false);
    }
}

#[test]
fn a_large_file_that_is_gone_is_loaded_once_theirs_are_taken_back() {
    let mut scene = View::Paged.open();
    let (host, mut tui) = editing(&scene, View::Paged);
    scene.go(":e<CR>");
    assert_eq!(scene.editor.message(), KEPT);
    completed(&host, &mut tui, "u");
    let disk = Change::InPlace.make(&scene);
    scene.go(":e!<CR>");
    assert_eq!((scene.editor.message().as_str(), told(&scene)), ("", 0));
    assert!(View::Paged.shows(&scene, disk));
}
