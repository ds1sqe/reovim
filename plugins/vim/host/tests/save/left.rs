//! A save says how it ended after the view that started it is gone.

use super::queued_quit::Scene;
use super::stop::word;
use super::{lines, saving};
use reovim_kernel_interface::Error;
use reovim_sdk::{cell, decode, ops, walk::ROOT};

const NAME: &str = "\"module/second/file\"";

/// `other` changed, in Hex or as text, with a write that Ctrl-C let go.
fn let_go(before: &str, hex: bool) -> Scene {
    let mut scene = Scene::new(before);
    scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
    scene.rig.file("third", b"third\n");
    if hex {
        scene.keys(":mount hex<CR>10lr4");
    }
    scene.keys(":w<CR>");
    assert!(scene.disk[1].started());
    scene.keys("<C-c>");
    let said = super::said(&mut scene.tui);
    assert_eq!(said, format!("Stopped waiting, still saving {NAME}"));
    scene
}

/// How many Buffers the Client holds, and how many saves of them it and
/// the server hold.
fn held(scene: &Scene) -> [usize; 3] {
    let ctx = scene.host.own();
    let children = |rd| ops::children(&ctx, rd).unwrap();
    let jobs = |rd| {
        let job = |rd: &_| ops::info(&ctx, *rd).unwrap().name.is_none();
        children(rd).into_iter().filter(job).count()
    };
    let buffers = cell::resolve(&ctx, ROOT, "/self/dev/buffers").unwrap();
    let client = jobs(ops::parent(&ctx, buffers).unwrap());
    let buffers = children(buffers);
    let written = buffers.iter().map(|draft| {
        let over = ops::lookup(&ctx, *draft, "over").unwrap();
        jobs(decode(&ops::bytes(&ctx, over).unwrap()).unwrap())
    });
    [buffers.len(), client, written.sum()]
}

/// The save ends as `result` once the view is left by `keys`.
fn ends(before: &str, hex: bool, keys: &str, result: Result<(), Error>) {
    let case = format!("{before:?} hex={hex} {keys} {result:?}");
    let mut scene = let_go(before, hex);
    scene.keys(keys);
    assert_eq!(scene.left, None, "{case}");
    assert_eq!(word(&scene.host), "", "{case}");
    let said = super::said(&mut scene.tui);
    assert!(!said.starts_with("E212"), "{case}: {said}");
    assert_eq!(saving(&scene.host).phase, "running", "{case}");
    let first = lines(&mut scene.tui)[0].clone();
    assert!(!first.starts_with("00000000"), "{case}: {first}");
    let [buffers, client, server] = held(&scene);
    assert_eq!([client, server], [1, 1], "{case}");
    scene.result = result;
    scene.settle();
    let said = super::said(&mut scene.tui);
    let mut disk = b"ysecond\n".to_vec();
    if result.is_ok() {
        disk[0] = if hex { b'I' } else { b'y' };
        assert_eq!(said, "written", "{case}");
        assert_eq!(word(&scene.host), "", "{case}");
    } else {
        disk.remove(0);
        assert!(said.starts_with("E212: Can't open file"), "{case}: {said}");
        let row = format!("not written: {NAME}");
        assert_eq!(word(&scene.host), row, "{case}");
    }
    assert_eq!(scene.disk[1].bytes(), disk, "{case}");
    assert_eq!(held(&scene), [buffers, 0, 0], "{case}");
    // Only a text that is not on disk keeps a plain quit back.
    scene.keys(":qa<CR>");
    assert_eq!(scene.left, result.is_ok().then_some(0), "{case}");
}

fn every_way(hex: bool) {
    let mut ways = vec![
        ("", ":b0<CR>"),
        ("", ":bn<CR>"),
        ("", ":e third<CR>"),
        (":split<CR>", ":close<CR>"),
        (":split<CR>", ":q<CR>"),
        (":split<CR>", "<C-w>w:only<CR>"),
    ];
    if hex {
        ways.push(("", ":umount<CR>"));
        ways.push(("", ":b1<CR>"));
    }
    for (before, keys) in ways {
        for result in [Ok(()), Err(Error::Denied)] {
            ends(before, hex, keys, result);
        }
    }
}

#[test]
fn a_save_of_a_text_says_how_it_ended_after_its_window_left() {
    every_way(false);
}

#[test]
fn a_save_of_a_hex_view_says_how_it_ended_after_the_view_is_gone() {
    every_way(true);
}

/// Ctrl-C and the way out can come before the server has the text.
#[test]
fn a_view_left_while_its_save_begins_loses_no_result() {
    let mut landed = 0;
    for turns in 0..8 {
        let mut scene = Scene::new("");
        scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
        scene.keys(":mount hex<CR>10lr4");
        let host = scene.host.clone();
        let frame = host.wire().frame_scope();
        scene.keys(":w<CR>");
        for _ in 0..turns {
            host.poll_owned();
            host.serve();
        }
        scene.keys("<C-c>");
        drop(frame);
        scene.keys(":b0<CR>");
        // After a held capture each turn takes one of these keys.
        for _ in 0..64 {
            scene.turn();
        }
        assert_eq!(lines(&mut scene.tui)[0], "before", "{turns}");
        let running = saving(&host).phase == "running";
        assert_eq!(running, scene.disk[1].started(), "{turns}");
        scene.settle();
        let told = super::messages(&host);
        let on_disk = scene.disk[1].bytes() == b"Isecond\n";
        let stopped = told.contains(&format!("Not written: {NAME}"));
        assert_eq!(on_disk, !stopped, "{turns}: {told}");
        assert_eq!(told.ends_with("written"), on_disk, "{turns}: {told}");
        assert!(!told.contains("E212"), "{turns}: {told}");
        assert_eq!(held(&scene), [2, 0, 0], "{turns}");
        landed += u8::from(on_disk);
    }
    assert!((1..8).contains(&landed), "{landed}");
}

/// What is typed into the text after the view is gone is newer than the
/// save: it stays, and it is still a change once the save has landed.
#[test]
fn a_change_after_the_view_is_gone_is_no_part_of_its_save() {
    let mut scene = let_go("", true);
    scene.keys(":umount<CR>Aend<Esc>");
    scene.settle();
    assert_eq!(super::said(&mut scene.tui), "written");
    assert!(lines(&mut scene.tui)[0].ends_with("end"));
    assert_eq!(scene.disk[1].bytes(), b"Isecond\n");
    scene.keys(":q<CR>");
    assert_eq!(scene.left, None);
    scene.keys(":w<CR>");
    scene.settle();
    assert_eq!(scene.disk[1].bytes(), b"Isecondend\n");
    scene.keys(":q<CR>");
    assert_eq!(scene.left, Some(0));
}

/// A forced quit takes the file as saved, as it does for a text.
#[test]
fn a_forced_quit_leaves_during_the_save_of_a_view_that_is_gone() {
    for result in [Ok(()), Err(Error::Denied)] {
        let mut scene = let_go("", true);
        scene.keys(":b0<CR>:qa!<CR>");
        assert_eq!(scene.left, Some(0));
        let ctx = scene.host.own();
        let told = scene.editor.finish_save(&ctx, || {
            scene.disk[1].complete(result);
            true
        });
        let named = told.is_some_and(|told| told.contains(NAME));
        assert_eq!(named, result.is_err(), "{result:?}");
    }
}

/// The same file is shown again as Hex before its save has landed.
fn shown_again(hex: bool) -> Scene {
    let mut scene = let_go("", hex);
    let leave = if hex { ":umount<CR>" } else { "" };
    scene.keys(&format!("{leave}:mount hex<CR>"));
    assert!(lines(&mut scene.tui)[0].starts_with("00000000"), "{hex}");
    scene
}

fn row(scene: &mut Scene) -> String {
    scene.tui.frame(80, 24).unwrap().status
}

#[test]
fn a_view_mounted_during_a_save_knows_that_it_landed() {
    for hex in [true, false] {
        let mut scene = shown_again(hex);
        assert!(row(&mut scene).contains("[+]"), "{hex}");
        scene.settle();
        assert_eq!(super::said(&mut scene.tui), "written", "{hex}");
        assert!(!row(&mut scene).contains("[+]"), "{hex}");
        scene.keys(":qa<CR>");
        assert_eq!(scene.left, Some(0), "{hex}");
    }
}

#[test]
fn a_view_mounted_during_a_save_that_fails_stays_changed() {
    for hex in [true, false] {
        let mut scene = shown_again(hex);
        scene.result = Err(Error::Denied);
        scene.settle();
        assert!(super::said(&mut scene.tui).starts_with("E212"), "{hex}");
        scene.keys("l");
        assert!(row(&mut scene).contains("[+]"), "{hex}");
        scene.keys(":qa<CR>");
        assert_eq!(scene.left, None, "{hex}");
    }
}

/// Newer than the save: also when the save lands in the middle of it.
#[test]
fn a_change_in_a_view_mounted_during_a_save_stays_a_change() {
    for (before, after) in [("11lr5", ""), ("11lR5", "<Esc>")] {
        for hex in [true, false] {
            let case = format!("{before} {hex}");
            let mut scene = shown_again(hex);
            scene.keys(before);
            scene.settle();
            assert_eq!(scene.disk[1].bytes()[1..], *b"second\n", "{case}");
            let first = scene.disk[1].bytes()[0];
            scene.keys(after);
            scene.turn();
            assert!(row(&mut scene).contains("[+]"), "{case}");
            scene.keys(":qa<CR>");
            assert_eq!(scene.left, None, "{case}");
            scene.keys(":w<CR>");
            scene.settle();
            let now = [first & 0xf0 | 5];
            assert_eq!(scene.disk[1].bytes()[..1], now, "{case}");
            assert_eq!(scene.disk[1].bytes()[1..], *b"second\n", "{case}");
            scene.keys(":qa<CR>");
            assert_eq!(scene.left, Some(0), "{case}");
        }
    }
}

/// A view that goes takes nothing from a save of another file.
#[test]
fn a_view_left_during_the_save_of_another_file_leaves_that_save_its_name() {
    let mut scene = Scene::new("");
    scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
    scene.keys(":b0<CR>ix<Esc>:w<CR>");
    assert!(scene.disk[0].started());
    scene.keys("<C-c>:b1<CR>:mount hex<CR>:umount<CR>");
    scene.result = Err(Error::Denied);
    scene.settle();
    let row = "not written: \"module/controlled/file\"";
    assert_eq!(word(&scene.host), row);
}
