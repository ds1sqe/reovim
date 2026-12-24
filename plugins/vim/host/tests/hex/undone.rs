//! Undo, redo and every edit in a window that is behind the shared text.

use super::{Change, Host, KEPT, Rc, Scene, Tui, View, completed, first, peer};
use reovim_client_api::draft;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;
use reovim_text_api::history;

const VIEWS: [View; 3] = [View::Text, View::Hex, View::Paged];

/// Another Client whose edits went with our `:e!`: its window still
/// shows the edited text, and the file is another program's.
fn dropped(view: View) -> (Scene, Rc<Host>, Tui, u8) {
    let mut scene = view.open();
    let (host, mut tui) = peer(&scene);
    let keys = match view {
        View::Text => "rPyyqaxuq",
        View::Hex => ":mount hex<CR>10lrByyqarCuq",
        View::Paged => ":mount hex<CR>10lrB",
    };
    completed(&host, &mut tui, keys);
    let theirs = Change::Renamed.make(&scene);
    scene.go(":e!<CR>");
    assert_eq!(scene.editor.message(), KEPT, "{view:?}");
    scene.go(":e!<CR>");
    assert!(view.shows(&scene, theirs), "{view:?}");
    (scene, host, tui, theirs)
}

fn row(tui: &mut Tui) -> String {
    tui.frame(120, 24).unwrap().status
}

/// The rows of the window without the status row.
fn text(tui: &mut Tui) -> Vec<String> {
    tui.frame(120, 24).unwrap().lines[..23].to_vec()
}

/// `keys` in the window that is behind: W12, and nothing moves.
fn refused(view: View, keys: &str) {
    let case = format!("{view:?} {keys}");
    let (mut scene, host, mut tui, theirs) = dropped(view);
    let shown = text(&mut tui);
    completed(&host, &mut tui, keys);
    let said = row(&mut tui);
    assert_eq!(said.matches("W12: changed in").count(), 1, "{case}: {said}");
    if matches!(keys, "u" | "<C-r>") {
        assert_eq!(text(&mut tui), shown, "{case}");
    }
    assert_eq!(scene.source_byte(0), theirs, "{case}");
    completed(&host, &mut tui, ":w<CR>");
    let said = row(&mut tui);
    assert!(said.contains("W12: changed in"), "{case}: {said}");
    assert_eq!(first(&scene), theirs, "{case}");
    // The Client that loaded the file goes on with it.
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), "written", "{case}");
    assert_eq!(first(&scene), theirs, "{case}");
}

#[test]
fn undo_in_a_window_behind_says_so_and_moves_nothing() {
    for view in VIEWS {
        for keys in ["u", "<C-r>", "3u"] {
            refused(view, keys);
        }
    }
    // A macro that edits and undoes; a paged view takes none.
    refused(View::Text, "@a");
    refused(View::Hex, "@a");
}

#[test]
fn no_edit_in_a_window_behind_moves_the_shared_text() {
    for keys in [".", "p", ">>", "gUU", ":g/./d<CR>", ":s/o/0/<CR>", "dd", "iZ"]
    {
        let keys = if keys == "iZ" { "iZ<Esc>u" } else { keys };
        refused(View::Text, keys);
    }
    for view in [View::Hex, View::Paged] {
        refused(view, "010lrA");
    }
}

/// A split of one Client that shows the text beside its hex view.
#[test]
fn undo_of_a_text_beside_its_changed_view_says_so() {
    let mut scene = View::Text.open();
    scene.go(":split<CR>:mount hex<CR>10lrA<C-w>j");
    let changed = scene.source_byte(0);
    assert_ne!(changed, b'y');
    scene.go("u");
    let said = scene.editor.message();
    assert!(said.starts_with("W12: changed in"), "{said}");
    assert_eq!(scene.source_byte(0), changed);
    scene.go(":e!<CR>u");
    assert_eq!(scene.source_byte(0), b'y', "{}", scene.editor.message());
}

/// Undo asks for a head, and a window that shows it still moves back.
#[test]
fn undo_after_loading_the_other_edits_takes_them_back() {
    for view in VIEWS {
        let mut scene = view.open();
        let before = scene.source_byte(0);
        let (host, mut tui) = peer(&scene);
        let mount = if view == View::Text { "" } else { ":mount hex<CR>" };
        completed(&host, &mut tui, &format!("{mount}{}", view.edit().0));
        assert_ne!(scene.source_byte(0), before, "{view:?}");
        scene.go("u");
        assert!(scene.editor.message().starts_with("W12"), "{view:?}");
        scene.go(":e!<CR>u");
        assert_eq!(scene.editor.message(), "", "{view:?}");
        assert_eq!(scene.source_byte(0), before, "{view:?}");
        assert!(view.shows(&scene, before), "{view:?}");
        scene.go("<C-r>");
        assert_ne!(scene.source_byte(0), before, "{view:?}");
    }
}

/// What a program that calls the undo or redo of a draft is told.
fn sent(view: View, back: bool) {
    let (scene, host, tui, theirs) = dropped(view);
    let ctx = host.own();
    let mut calls: &dyn Calls = &ctx;
    let rights = Rights::READ | Rights::WRITE;
    let h = ctx.open(tui.over().unwrap(), rights).unwrap();
    for _ in 0..2 {
        let mut call = history::Call(&mut calls, h);
        let moved = if back { call.undo() } else { call.redo() };
        assert_eq!(moved, Err(Error::Stale), "{view:?} {back}");
    }
    let status = draft::Call(&mut calls, h).status().unwrap();
    assert_eq!(status.error, "stale", "{view:?} {back}");
    ops::close(&ctx, h).unwrap();
    assert_eq!(scene.source_byte(0), theirs, "{view:?} {back}");
}

#[test]
fn an_undo_that_a_program_sends_is_refused_as_a_key_is() {
    for view in VIEWS {
        sent(view, true);
        sent(view, false);
    }
}

/// The other Client types and undoes `count` times; nothing of it is in
/// the way of what is typed here.
fn unhindered(view: View, count: usize) {
    let case = format!("{view:?} {count}");
    let mut scene = view.open();
    let before = scene.source_byte(0);
    let (host, mut tui) = peer(&scene);
    if view != View::Text {
        completed(&host, &mut tui, ":mount hex<CR>");
    }
    let (edit, mine) = view.edit();
    let edit: &str = &format!("0{edit}");
    let place = &edit[..edit.len() - 1];
    let edits = ["", "A", "B", "C"][..=count].join(place);
    let mut theirs = || {
        completed(&host, &mut tui, &edits);
        completed(&host, &mut tui, &"u".repeat(count));
    };
    theirs();
    for (keys, byte) in
        [(edit, mine), ("u", before), (edit, mine), ("u", before)]
    {
        scene.go(keys);
        assert_eq!(scene.editor.message(), "", "{case} {keys}");
        assert_eq!(scene.source_byte(0), byte, "{case} {keys}");
        assert!(view.shows(&scene, byte), "{case} {keys}");
    }
    theirs();
    scene.go(edit);
    scene.go(":w<CR>");
    assert_eq!(scene.editor.message(), "written", "{case}");
    assert_eq!(first(&scene), mine, "{case}");
}

#[test]
fn edits_that_another_client_undid_do_not_hinder_ours() {
    for count in 1..4 {
        unhindered(View::Text, count);
    }
    unhindered(View::Hex, 2);
    unhindered(View::Paged, 2);
}

#[test]
fn fast_edits_after_undone_ones_of_another_client_all_undo() {
    for count in 1..4 {
        let mut scene = View::Text.open();
        let (host, mut tui) = peer(&scene);
        let edits = ["rP", "rQ", "rR"][..count].concat();
        completed(&host, &mut tui, &(edits + &"u".repeat(count)));
        scene.go("rAlrBlrCuuu");
        assert_eq!(scene.editor.message(), "", "{count}");
        assert_eq!(scene.source_byte(0), b'y', "{count}");
        scene.go("rAxiZ<Esc>u:w<CR>");
        assert_eq!(scene.editor.message(), "written", "{count}");
    }
}
