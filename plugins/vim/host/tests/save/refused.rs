//! A save that is refused or fails drops the keys behind it, names its
//! file on the row and leaves the editor open.

use super::common::call;
use super::no_room::read;
use super::queued_quit::Scene;
use super::stop::word;
use super::{Editor, Rc, Rig, file, lines, said, saving, typed};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_rig::opened;
use reovim_sdk::{cell, store, walk::ROOT};

const FORCES: [&str; 4] = [":q!<CR>", "ZQ", ":qa!<CR>", ":cq<CR>"];

/// How each of these is refused before it has a job. `file` is shown.
const REFUSED: [(&str, &str, &str); 6] = [
    (":w taken<CR>", "E13:", "\"taken\""),
    (":wq taken<CR>", "E13:", "\"taken\""),
    (":w folder<CR>", "E17:", "\"folder\""),
    (":w! folder<CR>", "E502:", "\"folder\""),
    (":w taken/below<CR>", "E212:", "\"taken/below\""),
    (":new<CR>:w<CR>", "E32:", "[No Name]"),
];

/// The row when keys behind the refusal were dropped.
fn waits(names: &str) -> String {
    format!("Refused, keys are dropped until Esc; not written: {names}")
}

fn refusing(before: &str) -> Scene {
    let mut scene = Scene::new(before);
    scene.rig.file("taken", b"theirs\n");
    std::fs::create_dir(scene.rig.dir().join("folder")).unwrap();
    scene.keys(":b0<CR>ix<Esc>");
    assert_eq!(lines(&mut scene.tui)[0], "xbefore");
    scene
}

#[test]
fn a_refused_save_drops_the_quit_behind_it_and_names_its_file() {
    for (save, error, name) in REFUSED {
        for force in FORCES {
            let case = format!("{save} {force}");
            let mut scene = refusing("");
            // The running save holds the keys until it has ended.
            scene.keys(":w<CR>iz<Esc>");
            assert!(scene.disk[0].started(), "{case}");
            scene.keys(save);
            scene.keys(force);
            scene.settle_as([&b"xbefore\n"[..], b"second\n"]);
            assert_eq!(scene.left, None, "{case}");
            let message = said(&mut scene.tui);
            assert!(message.starts_with(error), "{case}: {message}");
            assert_eq!(word(&scene.host), waits(name), "{case}");
            assert!(scene.editor.take_save_refused(), "{case}");
        }
    }
}

/// Alone, the rest of a command whose beginning was dropped would run as
/// another one. No key runs until Esc, whatever it is.
#[test]
fn no_key_runs_behind_a_refused_save_until_esc() {
    for (dropped, rest) in [
        ("j", "u"),
        (":", "up<CR>"),
        ("/", "x<CR>dd"),
        ("\"", "xp"),
        ("d", "d"),
        ("i", "dd"),
        ("V<Esc>", "x"),
    ] {
        let mut scene = refusing("");
        scene.keys("yl:w<CR>");
        assert!(scene.disk[0].started(), "{dropped}");
        scene.keys(":w taken<CR>");
        scene.keys(dropped);
        scene.settle_as([&b"xbefore\n"[..], b"second\n"]);
        scene.keys(rest);
        assert_eq!(word(&scene.host), waits("\"taken\""), "{dropped}");
        assert_eq!(read(&scene.host, "mode"), "normal\n", "{dropped}");
        let message = said(&mut scene.tui);
        assert!(message.starts_with("E13:"), "{dropped}: {message}");
        assert_eq!(lines(&mut scene.tui)[0], "xbefore", "{dropped}");
        scene.keys("<Esc>rz");
        assert_eq!(lines(&mut scene.tui)[0], "zbefore", "{dropped}");
    }
}

/// A paste is dropped whole with the keys, and starts the wait alone too.
/// It may be laid aside behind half a command.
#[test]
fn a_paste_behind_a_refused_save_is_dropped_whole() {
    for (before, after) in [("", ""), ("", "x"), ("i", ""), ("d", "l")] {
        let case = format!("{before} {after}");
        let mut scene = refusing("");
        scene.keys("yl:w<CR>");
        assert!(scene.disk[0].started(), "{case}");
        scene.keys(":w taken<CR>");
        scene.keys(before);
        paste(&mut scene);
        scene.keys(after);
        scene.settle_as([&b"xbefore\n"[..], b"second\n"]);
        paste(&mut scene);
        assert_eq!(word(&scene.host), waits("\"taken\""), "{case}");
        assert_eq!(lines(&mut scene.tui)[0], "xbefore", "{case}");
        scene.keys("<Esc>");
        paste(&mut scene);
        assert_eq!(lines(&mut scene.tui)[0], "xdd", "{case}");
        assert_eq!(lines(&mut scene.tui)[1], "ubefore", "{case}");
    }
}

fn paste(scene: &mut Scene) {
    let key = scene.editor.keep_paste("dd\nu");
    scene.tui.key(key).unwrap();
}

/// A terminal still holds the keys behind a save that is refused at
/// once. It is told to drop them.
#[test]
fn a_refusal_tells_the_terminal_to_drop_what_it_holds() {
    for (save, error, name) in REFUSED {
        let mut scene = refusing("");
        assert!(!scene.editor.take_save_refused());
        scene.keys(save);
        let message = said(&mut scene.tui);
        assert!(message.starts_with(error), "{save}: {message}");
        assert_eq!(word(&scene.host), format!("not written: {name}"));
        assert!(scene.editor.take_save_refused(), "{save}");
        assert!(!scene.editor.take_save_refused(), "{save}");
        scene.keys("j");
        assert_eq!(word(&scene.host), "", "until the next key");
        assert!(!scene.editor.take_save_refused());
    }
}

#[test]
fn a_write_all_that_is_refused_one_file_writes_the_rest_and_stays_open() {
    for all in [":wa<CR>", ":wqa<CR>", ":xa<CR>"] {
        for force in FORCES {
            let case = format!("{all} {force}");
            // A new file whose name is a directory by the time of the save.
            let mut scene = refusing("");
            scene.keys(":e late<CR>iz<Esc>");
            std::fs::create_dir(scene.rig.dir().join("late")).unwrap();
            scene.keys(all);
            scene.keys(force);
            scene.settle();
            assert_eq!(scene.left, None, "{case}");
            assert_eq!(scene.saved(), [true, true], "{case}");
            assert_eq!(word(&scene.host), waits("\"late\""), "{case}");
            let message = said(&mut scene.tui);
            assert!(message.contains("directory"), "{case}: {message}");
            assert!(scene.editor.take_save_refused(), "{case}");
        }
    }
}

#[test]
fn a_save_refused_during_a_let_go_write_drops_what_follows() {
    for (save, names) in [
        (":w<CR>", "\"module/second/file\""),
        (":wq<CR>", "\"module/second/file\""),
        (":wqa<CR>", "\"module/controlled/file\", \"module/second/file\""),
    ] {
        let mut scene = Scene::new("ix<Esc>");
        scene.keys(":w<CR><C-c>iNEW<Esc>");
        assert!(!scene.editor.take_save_refused());
        scene.keys(save);
        assert!(scene.editor.take_save_refused(), "{save}");
        assert_eq!(word(&scene.host), format!("not written: {names}"));
        assert_eq!(said(&mut scene.tui), "The last save is still finishing");
        scene.settle();
        assert_eq!(scene.left, None);
        assert_eq!(scene.saved(), [false, true], "{save}");
        assert_eq!(word(&scene.host), format!("not written: {names}"));
    }
}

/// The first write of a new file resolves its name, and that alone can
/// make its directories.
#[test]
fn a_save_refused_during_a_let_go_write_makes_no_directory() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR><C-c>:e made/new<CR>iz<Esc>:w<CR>");
    assert_eq!(said(&mut scene.tui), "The last save is still finishing");
    assert!(!scene.rig.dir().join("made").exists());
}

#[test]
fn a_failed_write_names_its_file_and_tells_the_terminal() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR>:q!<CR>");
    assert!(!scene.editor.take_save_refused());
    scene.result = Err(Error::Denied);
    scene.settle();
    assert_eq!(scene.left, None);
    assert!(scene.editor.take_save_refused());
    assert_eq!(word(&scene.host), waits("\"module/second/file\""));
}

#[test]
fn a_save_that_a_binding_asks_for_is_no_exception() {
    let mut scene = refusing(":bind <lt>Space>s w taken<CR>");
    scene.keys(":w<CR>iz<Esc><Space>s:q!<CR>");
    scene.settle();
    assert_eq!(scene.left, None);
    assert_eq!(word(&scene.host), waits("\"taken\""));
}

/// The key comes in the same turn as the failure, so it was typed
/// before anybody could see it.
#[test]
fn a_failed_write_drops_the_key_that_comes_with_it() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR>");
    scene.disk[1].complete(Err(Error::Denied));
    // The `:` arrives in the turn that finds the failure.
    scene.keys(":");
    assert!(said(&mut scene.tui).starts_with("E212:"));
    assert_eq!(word(&scene.host), waits("\"module/second/file\""));
    scene.keys("<Esc>ix<Esc>");
    assert_eq!(lines(&mut scene.tui)[0], "xysecond");
}

/// Dropped keys count as read. Another buffer is not given them again.
#[test]
fn keys_dropped_by_a_failed_write_do_not_come_back_in_another_buffer() {
    let mut scene = Scene::new(":bind <lt>Space>x b0<CR>");
    scene.keys(":w<CR>");
    scene.disk[1].complete(Err(Error::Denied));
    scene.keys(":");
    scene.keys("<Esc><Space>x");
    assert_eq!(lines(&mut scene.tui)[0], "before");
}

#[test]
fn a_file_left_unwritten_twice_is_named_once() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR><C-c>iNEW<Esc>:w<CR>");
    scene.result = Err(Error::Denied);
    scene.settle();
    assert!(said(&mut scene.tui).starts_with("E212:"));
    assert_eq!(word(&scene.host), "not written: \"module/second/file\"");
}

/// The server does not take the bytes. It says so at once or, while the
/// Client is drawing, in a later turn.
#[test]
fn a_failed_capture_drops_the_quit_and_names_its_file() {
    for late in [false, true] {
        let mut scene = Scene::new("");
        // Somebody else is writing the file.
        let ctx = scene.host.own();
        let path = "/module/second/file";
        let target = cell::resolve(&ctx, ROOT, path).unwrap();
        let h = ctx.open(target, Rights::WRITE).unwrap();
        let mut caller = &ctx as &dyn Calls;
        store::Call(&mut caller, h).start(b"theirs\n".to_vec()).unwrap();
        let host = scene.host.clone();
        let frame = late.then(|| host.wire().frame_scope());
        scene.keys(if late { ":w<CR>:q!<CR>" } else { ":w<CR>" });
        drop(frame);
        for _ in 0..16 {
            scene.turn();
        }
        assert_eq!(scene.left, None, "{late}");
        let message = scene.editor.message();
        assert!(message.starts_with("E212:"), "{late}: {message}");
        let name = "\"module/second/file\"";
        // Only then was a quit typed behind it.
        let row =
            if late { waits(name) } else { format!("not written: {name}") };
        assert_eq!(word(&scene.host), row, "{late}");
        assert!(scene.editor.take_save_refused(), "{late}");
    }
}

/// `:w!` over the change of another Client sends the whole text at once,
/// and this text is more than one message holds.
#[test]
fn a_save_that_is_too_large_is_refused_with_the_name_of_its_file() {
    let rig = Rig::new("refused-too-large");
    rig.file("big", &vec![b'a'; 17 << 20]);
    let open = |editor: &Rc<Editor>| {
        let host = rig.utilities();
        let table = super::common::one(editor.clone());
        let file = Some("big");
        opened(&host, table, rig.clipping(), "", file, None)
            .map(|tui| (host, tui))
            .unwrap()
    };
    let editor = Editor::new();
    let (host, mut tui) = open(&editor);
    let (_peer, mut other) = open(&Editor::new());
    typed(&mut tui, "iy");
    typed(&mut other, "ix<Esc>");
    typed(&mut tui, "<Esc>:w!<CR>");
    let message = editor.message();
    assert!(message.starts_with("Draft too large"), "{message}");
    assert_eq!(word(&host), "not written: \"big\"");
    assert!(editor.take_save_refused());
}

/// Passing over a buffer with no name is no refusal of a file.
#[test]
fn a_write_all_past_an_unnamed_buffer_tells_the_terminal_nothing() {
    let mut scene = Scene::new("ix<Esc>:new<CR>iz<Esc>");
    scene.keys(":wa<CR>");
    scene.settle();
    assert!(said(&mut scene.tui).starts_with("E141:"));
    assert!(!scene.editor.take_save_refused());
    assert_eq!(word(&scene.host), "");
}

/// The refusal comes before the quit, or after it with the last file.
#[test]
fn a_quit_during_a_write_all_goes_with_the_refusal_of_any_file() {
    for early in [false, true] {
        let mut scene = one_file_of_all_refused(early);
        scene.keys(":qa!<CR>");
        stays_open(scene, early, &waits("\"late\""));
        let scene = one_file_of_all_refused(early);
        call(&scene.host, "cquit");
        stays_open(scene, early, "not written: \"late\"");
    }
}

/// `late` is refused before the last write of `:wa` starts, or after it.
/// That write runs.
fn one_file_of_all_refused(early: bool) -> Scene {
    let mut scene = refusing("");
    scene.keys(":e late<CR>iz<Esc>");
    std::fs::create_dir(scene.rig.dir().join("late")).unwrap();
    let third = early.then(|| file(&scene.rig, &scene.host, "third"));
    scene.keys(":wa<CR>");
    scene.disk[0].complete(Ok(()));
    scene.turn();
    if let Some(third) = third {
        scene.disk[1].complete(Ok(()));
        scene.turn();
        scene.disk[1] = third;
    }
    assert!(scene.disk[1].started());
    scene
}

fn stays_open(mut scene: Scene, early: bool, row: &str) {
    scene.disk[1].complete(Ok(()));
    scene.turn();
    scene.turn();
    assert_eq!(scene.left, None, "early={early}");
    assert_eq!(word(&scene.host), row, "early={early}");
}

/// The refusal that a write-all had met is not lost with the wait.
#[test]
fn ctrl_c_still_reports_what_a_write_all_was_refused_before() {
    let mut scene = refusing("");
    scene.keys(":e late<CR>iz<Esc>");
    std::fs::create_dir(scene.rig.dir().join("late")).unwrap();
    scene.keys(":wa<CR>");
    scene.disk[0].complete(Err(Error::Denied));
    scene.turn();
    assert!(scene.disk[1].started());
    scene.keys("<C-c>");
    let first = "not written: \"module/controlled/file\"";
    assert!(word(&scene.host).starts_with(first), "{}", word(&scene.host));
    let log = super::messages(&scene.host);
    assert!(log.contains("E212: Can't open file"), "{log}");
}

#[test]
fn a_long_name_is_cut_and_the_words_before_it_stay() {
    let long = "a-name-that-takes-most-of-the-line-in-a-narrow-window.rs";
    let mut scene = refusing("");
    scene.rig.file(long, b"theirs\n");
    scene.keys(&format!(":w {long}<CR>"));
    let cut = "not written: \"…e-in-a-narrow-window.rs\"";
    assert_eq!(word(&scene.host), cut);
}

/// A script saves while the first key of a binding is typed.
#[test]
fn ctrl_c_drops_a_half_typed_binding_with_the_save() {
    let mut scene = Scene::new("");
    scene.keys(":bind dx nohlsearch<CR>");
    scene.keys("d");
    call(&scene.host, "wall");
    assert_eq!(saving(&scene.host).phase, "running");
    scene.keys("<C-c>x");
    assert_eq!(lines(&mut scene.tui)[0], "second");
}

/// A script saves while a `:` line is open. The failure closes the line,
/// and its reason stays to be read.
#[test]
fn a_failed_write_closes_a_line_half_typed_and_says_why() {
    let mut scene = Scene::new("");
    scene.keys(":se");
    call(&scene.host, "wall");
    assert_eq!(saving(&scene.host).phase, "running");
    scene.result = Err(Error::Denied);
    scene.settle();
    assert_eq!(super::no_room::read(&scene.host, "mode"), "normal\n");
    let said = scene.editor.message();
    assert!(said.starts_with("E212: Can't open file"), "{said}");
}
