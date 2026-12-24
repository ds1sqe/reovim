//! Ctrl-C typed during a save ends the wait and all it had left to do.

use super::queued_quit::Scene;
use super::{Host, Step, lines, saving, typed};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::history;

/// What the row says while keys wait, with or without passive bars.
pub fn word(host: &Host) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/pending").unwrap();
    let word = String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap();
    word.trim_start().replace('\n', "; ")
}

fn message(scene: &mut Scene) -> String {
    super::said(&mut scene.tui)
}

#[test]
fn the_row_says_what_waits_and_that_ctrl_c_stops_it() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR>");
    assert_eq!(word(&scene.host), "");
    assert_eq!(message(&mut scene), "writing");
    scene.keys(":q!<CR>");
    let waits = "waiting for write (4 queued), Ctrl-C stops it";
    assert_eq!(word(&scene.host), waits);
    scene.keys("<C-c>");
    assert_eq!(word(&scene.host), "");
}

#[test]
fn ctrl_c_lets_a_sealed_write_go_and_a_quit_then_leaves_at_once() {
    for first in [":w<CR>", ":wq!<CR>", ":wq<CR>", "ZZ", ":x<CR>"] {
        for (force, code) in
            [(":q!<CR>", 0), ("ZQ", 0), (":qa!<CR>", 0), (":cq<CR>", 1)]
        {
            let case = format!("{first} {force}");
            let mut scene = Scene::new("");
            scene.keys(first);
            scene.keys("ix<Esc>:q!<CR><C-c>");
            assert_eq!(scene.left, None, "{case}");
            assert_eq!(lines(&mut scene.tui)[0], "ysecond", "{case}");
            let said = message(&mut scene);
            assert!(said.starts_with("Stopped waiting, still "), "{said}");
            assert_eq!(saving(&scene.host).phase, "running", "{case}");
            scene.keys(force);
            assert_eq!(scene.left, Some(code), "{case}");
            assert_eq!(scene.saved(), [false, false], "{case}");
            scene.settle();
            assert_eq!(scene.saved(), [false, true], "{case}");
        }
    }
}

#[test]
fn a_let_go_write_reports_its_result_and_keeps_later_keys() {
    for (result, phase, words) in [
        (Ok(()), "done", "written"),
        (Err(Error::Denied), "failed", "E212: Can't open file"),
    ] {
        let mut scene = Scene::new("");
        scene.result = result;
        scene.keys(":wq<CR><C-c>");
        let running = saving(&scene.host);
        scene.keys("ix<Esc>");
        assert_eq!(lines(&mut scene.tui)[0], "xysecond");
        scene.settle();
        assert_eq!(scene.left, None);
        let ended = saving(&scene.host);
        assert_eq!((ended.phase.as_str(), ended.sequence), (phase, 1));
        assert_eq!(running.sequence, 1);
        assert!(message(&mut scene).starts_with(words));
        assert_eq!(scene.saved(), [false, result.is_ok()]);
        assert_eq!(lines(&mut scene.tui)[0], "xysecond");
        scene.keys(":q<CR>");
        assert!(message(&mut scene).starts_with("E37:"));
    }
}

#[test]
fn another_save_is_refused_until_a_let_go_write_has_ended() {
    for again in [
        ":w<CR>",
        ":w!<CR>",
        ":w copy<CR>",
        ":1w!<CR>",
        ":1w copy<CR>",
        ":wa<CR>",
        ":wqa<CR>",
        ":wq<CR>",
        ":x<CR>",
        "ZZ",
    ] {
        let mut scene = Scene::new("ix<Esc>");
        scene.keys(":w<CR><C-c>");
        let running = saving(&scene.host);
        scene.keys(again);
        assert_eq!(
            message(&mut scene),
            "The last save is still finishing",
            "{again}"
        );
        let word = word(&scene.host);
        // Some of the lines are not a save of the Buffer.
        let name = match again {
            ":1w!<CR>" | ":1w copy<CR>" => "",
            ":w copy<CR>" => "copy\"",
            _ => "second/file\"",
        };
        assert_eq!(word.is_empty(), name.is_empty(), "{again}: {word}");
        assert!(word.contains(name), "{again}: {word}");
        assert_eq!(scene.left, None, "{again}");
        assert_eq!(saving(&scene.host), running, "{again}");
        scene.settle();
        assert_eq!(scene.left, None, "{again}");
        assert_eq!(scene.saved(), [false, true], "{again}");
        assert_eq!(saving(&scene.host).sequence, running.sequence);
        scene.keys(":wa<CR>");
        scene.settle();
        assert_eq!(scene.saved(), [true, true], "{again}");
    }
}

const OVER: &str = ":b0<CR>:w! module/second/file<CR>";

/// The refused `:w` asked for no more than the save that then landed.
#[test]
fn a_save_that_lands_takes_its_name_off_the_row() {
    let [first, second] =
        ["\"module/controlled/file\"", "\"module/second/file\""];
    for (keys, refused, landed) in [
        (":w<CR>", second.into(), String::new()),
        (":wa<CR>", format!("{first}, {second}"), first.into()),
        // This text is on no disk.
        ("ix<Esc>:w<CR>", second.into(), second.into()),
        (":w copy<CR>", "\"copy\"".into(), "\"copy\"".into()),
        // The text of another file under this name.
        (OVER, second.into(), second.into()),
        // The save of a file with no change, which did not run.
        (":b0<CR>u:w<CR>", first.into(), first.into()),
    ] {
        let mut scene = Scene::new("ix<Esc>");
        scene.keys(":w<CR><C-c>");
        scene.keys(keys);
        let left = |names: String| match names.as_str() {
            "" => names,
            _ => format!("not written: {names}"),
        };
        assert_eq!(word(&scene.host), left(refused), "{keys}");
        scene.disk[1].complete(Ok(()));
        while saving(&scene.host).phase == "running" {
            scene.turn();
        }
        assert_eq!(message(&mut scene), "written", "{keys}");
        assert_eq!(word(&scene.host), left(landed), "{keys}");
    }
}

/// An undo that nobody typed leaves the name there: the text that was
/// refused is on no disk.
#[test]
fn a_save_that_lands_leaves_the_name_of_a_refused_text_undone_since() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR><C-c>ix<Esc>:w<CR>");
    let left = word(&scene.host);
    let ctx = scene.host.own();
    let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap();
    let h = ctx.open(draft, Rights::READ | Rights::WRITE).unwrap();
    let mut caller: &dyn Calls = &ctx;
    history::Call(&mut caller, h).undo().unwrap();
    ops::close(&ctx, h).unwrap();
    scene.turn();
    assert_eq!(lines(&mut scene.tui)[0], "ysecond");
    scene.settle();
    assert_eq!(message(&mut scene), "written");
    assert_eq!(word(&scene.host), left);
    assert_eq!(left, "not written: \"module/second/file\"");
}

/// A script types no key, so the first name still stands at the second.
#[test]
fn a_save_that_lands_leaves_a_name_that_two_texts_were_refused_for() {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":w<CR><C-c>");
    scene.keys(OVER);
    super::common::call(&scene.host, "wall");
    scene.turn();
    let left =
        "not written: \"module/controlled/file\", \"module/second/file\"";
    assert_eq!(word(&scene.host), left);
    scene.settle();
    assert_eq!(message(&mut scene), "written");
    assert_eq!(word(&scene.host), left);
}

#[test]
fn ctrl_c_drops_the_files_a_write_all_had_not_begun() {
    for first in [":wa<CR>", ":wqa<CR>"] {
        let mut scene = Scene::new("ix<Esc>");
        scene.keys(first);
        assert!(scene.disk[0].started());
        scene.keys(":qa!<CR><C-c>");
        let said = message(&mut scene);
        let still = "still saving \"module/controlled/file\"";
        assert!(said.ends_with(still), "{said}");
        let left = "not written: \"module/second/file\"";
        assert_eq!(word(&scene.host), left);
        // The word of the other file does not hide the one left.
        scene.settle();
        assert_eq!(message(&mut scene), "written");
        assert_eq!(word(&scene.host), left);
        assert_eq!(scene.left, None);
        assert_eq!(scene.saved(), [true, false]);
        scene.keys(":q!<CR>");
        assert_eq!(scene.left, Some(0));
        assert_eq!(scene.saved(), [true, false]);
        // The row has named it, and the person chose to go.
        let ctx = scene.host.own();
        let told = scene.editor.finish_save(&ctx, || panic!("no write"));
        assert_eq!(told, None);
    }
}

/// The Ctrl-C before it says nothing of the files of a later `:wa`.
#[test]
fn leaving_during_a_later_write_all_names_what_it_had_not_begun() {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":wa<CR><C-c>");
    scene.settle();
    scene.keys(":b0<CR>iz<Esc>:wa<CR>");
    assert!(scene.disk[0].started());
    let told = scene.editor.finish_save(&scene.host.own(), || false);
    let told = told.unwrap();
    assert!(told.contains("not written: \"module/second/file\""), "{told}");
}

#[test]
fn ctrl_c_names_a_new_file_that_a_write_all_had_not_made() {
    let mut scene = Scene::new("ix<Esc>:e draft.txt<CR>iz<Esc>");
    scene.keys(":wa<CR><C-c>");
    let word = word(&scene.host);
    assert!(word.ends_with(", \"draft.txt\""), "{word}");
}

#[test]
fn ctrl_c_does_not_name_a_file_with_nothing_to_write() {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":w<CR>");
    scene.settle();
    scene.keys(":wa<CR><C-c>");
    assert!(scene.disk[0].started());
    let said = message(&mut scene);
    assert!(
        said.ends_with("still saving \"module/controlled/file\""),
        "{said}"
    );
    assert_eq!(word(&scene.host), "");
}

#[test]
fn quits_after_ctrl_c_do_not_return_to_the_file_still_being_saved() {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":wq!<CR><C-c>:q!<CR>");
    scene.turn();
    assert_eq!(scene.left, None);
    assert_eq!(lines(&mut scene.tui)[0], "xbefore");
    assert!(message(&mut scene).starts_with("E162:"));
    scene.keys(":q!<CR>");
    assert_eq!(scene.left, Some(0));
    scene.settle();
    assert_eq!(scene.saved(), [false, true]);
}

#[test]
fn a_window_can_change_while_a_let_go_write_ends() {
    let mut scene = Scene::new("");
    scene.keys(":split<CR>:w<CR><C-c>:q<CR>");
    assert_eq!(scene.left, None);
    scene.keys(":b0<CR>");
    scene.turn();
    assert_eq!(lines(&mut scene.tui)[0].trim_end(), "before");
    scene.settle();
    assert_eq!(scene.saved(), [false, true]);
    assert!(message(&mut scene).starts_with("written"));
}

#[test]
fn ctrl_c_ends_a_wait_for_the_server_to_take_the_bytes() {
    let mut scene = Scene::new("");
    let host = scene.host.clone();
    let frame = host.wire().frame_scope();
    scene.keys(":wq<CR>");
    while !scene.disk[1].started() {
        host.poll_owned();
        host.serve();
    }
    scene.keys(":q!<CR><C-c>");
    assert_eq!(scene.left, None);
    assert!(message(&mut scene).starts_with("Stopped waiting, still "));
    scene.keys("ZQ");
    assert_eq!(scene.left, Some(0));
    drop(frame);
    scene.settle();
    assert_eq!(scene.saved(), [false, true]);
}

#[test]
fn a_ctrl_c_that_nobody_typed_does_not_stop_a_save() {
    let mut scene = Scene::new("");
    // The macro has the Ctrl-C that stopped the write it recorded.
    scene.keys("qa:w<CR><C-c>q");
    scene.settle();
    scene.keys("ix<Esc>");
    let sequence = saving(&scene.host).sequence;
    scene.keys("@a");
    let running = saving(&scene.host);
    assert_eq!(running.phase, "running");
    assert!(running.sequence > sequence);
    scene.keys(":cq<CR>");
    scene.turn();
    assert_eq!(scene.left, None);
    assert_eq!(saving(&scene.host), running);
    scene.disk[1].complete(Ok(()));
    let step = reovim_rig::finish_write(&scene.host, &mut scene.tui);
    assert_eq!(step, Step::Quit(1));
}

#[test]
fn keys_after_ctrl_c_run_and_an_idle_ctrl_c_changes_nothing() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR>ia<Esc><C-c>ib<Esc>");
    assert_eq!(lines(&mut scene.tui)[0], "bysecond");
    scene.settle();
    typed(&mut scene.tui, "<C-c>");
    assert_eq!(saving(&scene.host).phase, "done");
    assert_eq!(lines(&mut scene.tui)[0], "bysecond");
}

#[test]
fn ctrl_c_drops_the_lines_a_global_write_had_not_reached() {
    let (_rig, source, host, mut tui) = super::fixture("stop-global");
    typed(&mut tui, "olast<Esc>:g/./.w!<CR>:q!<CR><C-c>");
    assert_eq!(word(&host), "");
    typed(&mut tui, ":g/./s/^/z/<CR>");
    assert_eq!(lines(&mut tui)[..2], ["zbefore", "zlast"]);
    source.complete(Ok(()));
    let step = reovim_rig::finish_write(&host, &mut tui);
    assert!(!matches!(step, Step::Quit(_)));
    assert!(!source.started());
    assert_eq!(source.bytes(), b"before\n");
    typed(&mut tui, ":g/./s/^/z/<CR>");
    assert_eq!(lines(&mut tui)[..2], ["zzbefore", "zzlast"]);
    assert_eq!(typed(&mut tui, ":q!<CR>"), Step::Quit(0));
}

#[test]
fn ctrl_c_drops_a_quit_that_a_script_asked_for() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR>");
    super::common::call(&scene.host, "cquit");
    scene.turn();
    assert_eq!(word(&scene.host), "waiting for write, Ctrl-C stops it");
    scene.keys("<C-c>");
    scene.settle();
    assert_eq!(scene.left, None);
    assert_eq!(scene.saved(), [false, true]);
}

#[test]
fn a_let_go_write_that_fails_keeps_the_keys_still_queued() {
    let mut scene = Scene::new("");
    let host = scene.host.clone();
    let frame = host.wire().frame_scope();
    scene.keys(":w<CR>");
    while !scene.disk[1].started() {
        host.poll_owned();
        host.serve();
    }
    scene.keys("<C-c>");
    drop(frame);
    // After a held capture each turn takes one of these keys.
    let ctx = host.own();
    let keyboard = "/self/dev/input/keyboard";
    let keyboard = cell::resolve(&ctx, ROOT, keyboard).unwrap();
    let keys = reovim_plugin_vim::notation::keys("iabc<Esc>").unwrap();
    let keys = keys.iter().flat_map(|key| key.code().to_le_bytes()).collect();
    ops::put(&ctx, keyboard, keys).unwrap();
    scene.turn();
    assert_ne!(lines(&mut scene.tui)[0], "abcysecond");
    scene.result = Err(Error::Denied);
    scene.settle();
    assert_eq!(saving(&host).phase, "failed");
    assert_eq!(lines(&mut scene.tui)[0], "abcysecond");
}
