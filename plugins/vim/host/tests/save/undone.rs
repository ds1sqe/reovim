//! A quit during a save compares the text with what the save writes.

use super::queued_quit::Scene;
use super::{lines, said};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{decode, ops};
use reovim_text_api::{history, text};

/// `other` changed, as text or in Hex, with a save that Ctrl-C let go.
fn let_go(hex: bool) -> Scene {
    let mut scene = Scene::new("");
    scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
    scene.keys(if hex { ":mount hex<CR>10lr4" } else { "" });
    scene.keys(":w<CR>");
    assert!(scene.disk[1].started());
    scene.keys("<C-c>");
    assert!(said(&mut scene.tui).starts_with("Stopped waiting"));
    scene
}

const fn written(hex: bool) -> &'static [u8] {
    if hex { b"Isecond\n" } else { b"ysecond\n" }
}

/// The undone text is on the screen; the save writes the change.
fn undone(hex: bool, undo: &str, quit: &str) {
    let case = format!("{hex} {undo} {quit}");
    let mut scene = let_go(hex);
    scene.keys(undo);
    scene.keys(quit);
    assert_eq!(scene.left, None, "{case}");
    let line = said(&mut scene.tui);
    assert!(line.starts_with("E37:"), "{case}: {line}");
    scene.settle();
    assert_eq!(scene.disk[1].bytes(), written(hex), "{case}");
    scene.keys(quit);
    assert_eq!(scene.left, None, "{case}");
    assert!(said(&mut scene.tui).starts_with("E37:"), "{case}");
    // It is a change like any other, and `:x` writes it.
    scene.keys(":x<CR>");
    scene.settle();
    assert_eq!(scene.left, Some(0), "{case}");
    let old: &[u8] = if hex { b"ysecond\n" } else { b"second\n" };
    assert_eq!(scene.disk[1].bytes(), old, "{case}");
}

#[test]
fn a_quit_after_an_undo_during_the_save_is_refused() {
    for quit in [":q<CR>", ":qa<CR>"] {
        for (hex, undo) in
            [(false, "u"), (false, "iz<Esc>uu"), (true, "u"), (true, "r5uu")]
        {
            undone(hex, undo, quit);
        }
    }
}

/// `:x` is a second save: refused, and the text stays.
#[test]
fn a_write_quit_after_an_undo_during_the_save_stays() {
    for hex in [false, true] {
        let mut scene = let_go(hex);
        scene.keys("u:x<CR>");
        let line = said(&mut scene.tui);
        assert!(line.starts_with("The last save is still"), "{hex}: {line}");
        scene.settle();
        assert_eq!(scene.left, None, "{hex}");
    }
}

/// The same text as in the save: the quit waits for the save to end.
fn waits(hex: bool, keys: &str, quit: &str, result: Result<(), Error>) {
    let case = format!("{hex} {keys} {quit} {result:?}");
    let mut scene = let_go(hex);
    scene.keys(keys);
    scene.keys(quit);
    assert_eq!(scene.left, None, "{case}");
    let word = super::stop::word(&scene.host);
    assert!(word.starts_with("waiting for write"), "{case}");
    scene.result = result;
    scene.settle();
    assert_eq!(scene.left, result.is_ok().then_some(0), "{case}");
    let saved = scene.disk[1].bytes() == written(hex);
    assert_eq!(saved, result.is_ok(), "{case}");
}

#[test]
fn a_quit_with_the_text_of_the_save_waits_for_it_and_leaves() {
    for (hex, again) in [(false, "iz<Esc>u"), (true, "r5u")] {
        for keys in ["", "u<C-r>", again] {
            waits(hex, keys, ":q<CR>", Ok(()));
            waits(hex, keys, ":qa<CR>", Ok(()));
            waits(hex, keys, ":q<CR>", Err(Error::Denied));
            waits(hex, keys, ":qa<CR>", Err(Error::Denied));
        }
    }
}

#[test]
fn ctrl_c_also_stops_the_quit_that_waits_for_a_let_go_save() {
    let mut scene = let_go(false);
    scene.keys(":q<CR><C-c>");
    assert!(said(&mut scene.tui).starts_with("Stopped waiting"));
    scene.settle();
    assert_eq!(scene.left, None);
    assert_eq!(scene.disk[1].bytes(), written(false));
    scene.keys(":q<CR>");
    assert_eq!(scene.left, Some(0));
}

/// Undone in a file that is not shown any more.
#[test]
fn every_way_out_asks_for_another_file_undone_during_its_save() {
    for (hex, keys) in [(false, "u:b0<CR>"), (true, "u:umount<CR>:b0<CR>")] {
        for quit in [":q<CR>", ":qa<CR>", ":q!<CR>"] {
            let case = format!("{hex} {quit}");
            let mut scene = let_go(hex);
            scene.keys(keys);
            assert_eq!(lines(&mut scene.tui)[0], "before", "{case}");
            scene.keys(quit);
            scene.turn();
            assert_eq!(scene.left, None, "{case}");
            let line = said(&mut scene.tui);
            assert!(line.starts_with("E162:"), "{case}: {line}");
        }
    }
    let mut scene = let_go(false);
    scene.keys("u:bd<CR>");
    assert!(said(&mut scene.tui).starts_with("E89:"));
}

/// The view stays in its window, and the quit comes from another one.
#[test]
fn a_view_undone_during_the_save_is_asked_about_from_another_window() {
    for save in [":mount hex<CR>:w<CR><C-c>", ":w<CR><C-c>:mount hex<CR>"] {
        for (undo, left) in [("u", None), ("u<C-r>", Some(0))] {
            let case = format!("{save} {undo}");
            let mut scene = Scene::new("");
            scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
            scene.keys(":split<CR>");
            scene.keys(save);
            scene.keys(undo);
            scene.keys("<C-w>w:b0<CR>:qa<CR>");
            assert_eq!(scene.left, None, "{case}");
            scene.settle();
            assert_eq!(scene.left, left, "{case}");
            assert_eq!(scene.disk[1].bytes(), written(false), "{case}");
        }
    }
}

/// Changed as text and saved from the view, or undone there.
#[test]
fn what_a_view_saved_or_undid_is_no_change_of_its_text() {
    for keys in [":w<CR>", "10lr4:w<CR>", "u"] {
        for quit in [":q<CR>", ":qa<CR>", ":x<CR>", ":wqa<CR>", ":q!<CR>"] {
            let case = format!("{keys} {quit}");
            let mut scene = Scene::new("");
            scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
            scene.keys(":mount hex<CR>");
            scene.keys(keys);
            scene.settle();
            scene.keys(quit);
            scene.settle();
            let line = said(&mut scene.tui);
            assert_eq!(scene.left, Some(0), "{case}: {line}");
        }
    }
}

/// The text has a change of its own that the view does not show.
#[test]
fn a_change_of_the_text_beside_a_saved_view_is_asked_about() {
    for (quit, warning) in [(":qa<CR>", "E37:"), ("<C-w>w:qa<CR>", "E162:")] {
        let mut scene = Scene::new("");
        scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
        scene.keys(":split<CR>:mount hex<CR>:w<CR>");
        scene.settle();
        scene.keys("<C-w>w:e!<CR>iNEW<Esc>");
        assert!(lines(&mut scene.tui).iter().any(|at| at.contains("NEW")));
        scene.keys(quit);
        assert_eq!(scene.left, None, "{quit}");
        let line = said(&mut scene.tui);
        assert!(line.starts_with(warning), "{quit}: {line}");
    }
}

/// The save began as text, and the view shows the undone text, or the
/// other way round. Neither way out leaves over the save.
#[test]
fn a_text_undone_in_the_other_draft_of_its_file_stays() {
    for (began, shown) in [
        ("", ":mount hex<CR>"),
        ("", ":split<CR>:mount hex<CR>"),
        (":mount hex<CR>", ":umount<CR>"),
        (":split<CR>:mount hex<CR>", "<C-w>w"),
    ] {
        for (quit, says) in [
            (":q<CR>", "E37:"),
            (":qa<CR>", "E37:"),
            (":x<CR>", "The last save is still"),
            ("ZZ", "The last save is still"),
        ] {
            let case = format!("{began} {shown} {quit}");
            let mut scene = Scene::new("");
            scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
            scene.keys(&format!("{began}:w<CR><C-c>{shown}u"));
            // The quit of one split closes it and leaves nothing.
            let split = case.contains("split") && quit == ":q<CR>";
            scene.keys(quit);
            let line = said(&mut scene.tui);
            assert!(split || line.starts_with(says), "{case}: {line}");
            scene.settle();
            assert_eq!(scene.left, None, "{case}");
            assert_eq!(scene.disk[1].bytes(), written(false), "{case}");
        }
    }
}

/// `other` is saving. The change that the save does not write is in the
/// window, in a hidden file, in a split, or in the view of `other`.
#[test]
fn a_change_of_its_own_refuses_a_quit_before_the_save_ends() {
    for (keys, quit, says) in [
        (":b0<CR>iz<Esc>", ":q<CR>", "E37:"),
        (":b0<CR>iz<Esc>", ":qa<CR>", "E37:"),
        (":b0<CR>:mount hex<CR>10lr4", ":q<CR>", "E37:"),
        (":b0<CR>:mount hex<CR>10lr4", ":qa<CR>", "E37:"),
        (":mount hex<CR>10lr4", ":q<CR>", "E37:"),
        (":mount hex<CR>10lr4", ":qa<CR>", "E37:"),
        (":b0<CR>iz<Esc>:b1<CR>", ":q<CR>", "E162:"),
        (":b0<CR>iz<Esc>:b1<CR>", ":qa<CR>", "E162:"),
        (":split<CR>:b0<CR>iz<Esc>", ":qa<CR>", "E37:"),
        (":split<CR>:b0<CR>iz<Esc><C-w>w", ":qa<CR>", "E162:"),
    ] {
        for result in [Ok(()), Err(Error::Denied)] {
            let case = format!("{keys} {quit} {result:?}");
            let mut scene = let_go(false);
            scene.keys(keys);
            scene.keys(quit);
            let line = said(&mut scene.tui);
            assert!(line.starts_with(says), "{case}: {line}");
            assert_eq!(super::stop::word(&scene.host), "", "{case}");
            scene.result = result;
            scene.settle();
            assert_eq!(scene.left, None, "{case}");
        }
    }
}

/// Nothing holds these up but the save.
#[test]
fn a_quit_beside_the_text_of_the_save_waits_for_it() {
    for keys in [
        ":b0<CR>",
        ":mount hex<CR>",
        ":split<CR>:mount hex<CR>",
        ":split<CR>:b0<CR>",
    ] {
        for (result, left) in [(Ok(()), Some(0)), (Err(Error::Denied), None)] {
            let mut scene = let_go(false);
            scene.keys(keys);
            scene.keys(":qa<CR>");
            assert_eq!(scene.left, None, "{keys}");
            let word = super::stop::word(&scene.host);
            assert!(word.starts_with("waiting for write"), "{keys}: {word}");
            scene.result = result;
            scene.settle();
            assert_eq!(scene.left, left, "{keys} {result:?}");
        }
    }
}

/// Another Client typed and undid something, so the server numbers the
/// next edit higher than this Client could know when the save began.
#[test]
fn a_quit_knows_the_saved_text_by_the_number_that_the_server_gave_it() {
    let mut scene = Scene::new("");
    let host = scene.host.clone();
    let ctx = host.own();
    let over = ops::lookup(&ctx, scene.tui.over().unwrap(), "over").unwrap();
    let buffer = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    let h = ctx.open(buffer, Rights::READ | Rights::WRITE).unwrap();
    let theirs = text::Edit { at: 0, len: 0, text: "their".into() };
    let mut calls: &dyn Calls = &ctx;
    text::Call(&mut calls, h).replace(theirs).unwrap();
    history::Call(&mut calls, h).undo().unwrap();
    ops::close(&ctx, h).unwrap();
    let frame = host.wire().frame_scope();
    scene.keys("iz<Esc>:w<CR>");
    for _ in 0..256 {
        host.poll_owned();
        host.serve();
    }
    assert!(scene.disk[1].started(), "{}", said(&mut scene.tui));
    // A quit asks the server who else holds the text; no frame does.
    drop(frame);
    scene.keys("<C-c>:q<CR>");
    let line = said(&mut scene.tui);
    assert!(!line.starts_with("E37:"), "{line}");
    scene.settle();
    assert_eq!(scene.left, Some(0));
    assert_eq!(scene.disk[1].bytes(), b"zysecond\n");
}
