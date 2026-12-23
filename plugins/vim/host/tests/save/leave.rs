//! Ordered input, forced quits and the result of a write after a split closes.

use super::common::current_window;
use super::queued_quit::Scene;
use super::{Step, fixture, lines, saving, typed};
use reovim_kernel_interface::Error;

#[test]
fn a_forced_quit_keeps_its_place_and_its_exit_code() {
    for (keys, code) in [
        ("j:qa!<CR>", 0),
        ("klZQ", 0),
        (":q!<CR>", 0),
        (":q!<C-j>", 0),
        (":quit!<CR>", 0),
        (":qall!<CR>", 0),
        (":cq<CR>", 1),
        (":cquit<CR>", 1),
    ] {
        let (_rig, source, host, mut tui) = fixture("quit-after-motion");
        typed(&mut tui, "ix<Esc>:w<CR>");
        assert!(!matches!(typed(&mut tui, keys), Step::Quit(_)), "{keys}");
        assert_eq!(saving(&host).phase, "running", "{keys}");
        source.complete(Ok(()));
        let step = reovim_rig::finish_write(&host, &mut tui);
        assert_eq!(step, Step::Quit(code), "{keys}");
        assert_eq!(source.bytes(), b"xbefore\n", "{keys}");
    }
}

#[test]
fn quit_text_keeps_its_place_in_queued_input() {
    for keys in [
        "xZQ",
        "iZQ:qa!<CR>",
        "A:q!<CR>",
        "/ZQ<CR>",
        ":echo :qa!<CR>",
        ":q! extra<CR>",
        "2ZQ",
        "dZQ",
        "fZQ",
        "tZQ",
        "mZQ",
        "\"aZQ",
        "<C-w>ZQ",
        "<Space>ZQ",
        "ZZ",
        ":wq<CR>",
        ":q<CR>",
    ] {
        let (_rig, source, host, mut tui) = fixture("save-keeps-order");
        typed(&mut tui, "ix<Esc>:w<CR>");
        assert!(!matches!(typed(&mut tui, keys), Step::Quit(_)), "{keys}");
        assert_eq!(saving(&host).phase, "running", "{keys}");
        assert_eq!(lines(&mut tui)[0], "xbefore", "{keys}");
        assert_eq!(source.bytes(), b"before\n");
    }
}

#[test]
fn a_queued_insert_really_inserts_the_quit_text() {
    let (_rig, source, _host, mut tui) = fixture("save-insert-quit");
    typed(&mut tui, ":w<CR>iZQ:qa!<Esc>");
    assert_eq!(lines(&mut tui)[0], "before");
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert_eq!(lines(&mut tui)[0], "ZQ:qa!before");
}

#[test]
fn a_mapping_decides_what_looks_like_a_quit() {
    for bind in [":bind ZQ set number<CR>", ":bind jZQ set number<CR>"] {
        let (_rig, source, host, mut tui) = fixture("save-bound-quit");
        typed(&mut tui, bind);
        typed(&mut tui, ":w<CR>");
        assert!(!matches!(typed(&mut tui, "jZQ"), Step::Quit(_)), "{bind}");
        assert_eq!(saving(&host).phase, "running");
        source.complete(Ok(()));
        assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
        assert!(lines(&mut tui)[0].trim_start().starts_with("1 before"));
    }
}

#[test]
fn a_bound_quit_waits_for_a_write() {
    let (_rig, source, _host, mut tui) = fixture("save-bound-force");
    typed(&mut tui, ":bind <lt>Leader>k qa!<CR>:w<CR>");
    assert!(!matches!(typed(&mut tui, "<Space>k"), Step::Quit(_)));
    source.complete(Ok(()));
    assert_eq!(tui.tick().unwrap(), Step::Quit(0));
}

#[test]
fn the_remaining_split_gets_the_real_result_of_a_whole_write() {
    use reovim_kernel_interface::Error;

    for (command, result) in [
        (":w<CR>", Ok(())),
        (":w<CR>", Err(Error::Denied)),
        (":wq<CR>", Ok(())),
        (":1w!<CR>", Ok(())),
    ] {
        let (_rig, source, host, mut tui) = fixture("split-whole-write");
        typed(&mut tui, "ix<Esc>:split<CR>");
        let before = current_window(&host);
        typed(&mut tui, command);
        let running = saving(&host);
        assert_eq!(running.phase, "running");
        assert!(!matches!(typed(&mut tui, "<C-c>ZQ"), Step::Quit(_)));
        assert_ne!(current_window(&host), before);
        assert_eq!(saving(&host), running);
        source.complete(result);
        let step = reovim_rig::finish_write(&host, &mut tui);
        assert!(!matches!(step, Step::Quit(_)), "{command}");
        let observed = saving(&host);
        assert_eq!(observed.sequence, running.sequence);
        if result.is_ok() {
            assert_eq!(observed.phase, "done");
            assert_eq!(observed.error, "");
            assert_eq!(source.bytes(), b"xbefore\n");
        } else {
            assert_eq!(observed.phase, "failed");
            let failure = "E212: Can't open file for writing: Denied";
            assert_eq!(observed.error, failure);
            assert_eq!(source.bytes(), b"before\n");
        }
    }
}

#[test]
fn a_closed_split_does_not_continue_a_write_all_or_its_quit() {
    let (rig, source, host, mut tui) = fixture("split-write-all");
    let other = super::second(&rig, &host);
    typed(&mut tui, "ix<Esc>:split<CR>:wqa<CR>");
    let running = saving(&host);
    assert!(source.started());
    assert!(!matches!(typed(&mut tui, "<C-c>:q!<CR>"), Step::Quit(_)));
    source.complete(Ok(()));
    assert!(!matches!(tui.tick().unwrap(), Step::Quit(_)));
    assert!(!other.started());
    assert_eq!(other.bytes(), b"second\n");
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(saving(&host).sequence, running.sequence);
    assert_eq!(saving(&host).phase, "done");
}

#[test]
fn a_force_after_ctrl_c_still_checks_another_modified_draft() {
    let (rig, source, host, mut tui) = fixture("quit-guard-other");
    let other = super::second(&rig, &host);
    typed(&mut tui, "ix<Esc>:w<CR>");
    assert!(source.started());
    assert!(!matches!(typed(&mut tui, "<C-c>ZQ"), Step::Quit(_)));
    assert_eq!(saving(&host).phase, "running");
    assert_eq!(lines(&mut tui)[0], "ysecond");
    let warning = super::said(&mut tui);
    assert!(warning.starts_with("E162:"), "{warning}");
    assert_eq!(other.bytes(), b"second\n");
    source.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(source.bytes(), b"xbefore\n");
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(lines(&mut tui)[0], "ysecond");
    assert_eq!(typed(&mut tui, ":qa!<CR>"), Step::Quit(0));
}

#[test]
fn a_closed_split_can_finish_writing_a_different_draft() {
    let (rig, source, host, mut tui) = fixture("quit-other-split");
    let other = super::second(&rig, &host);
    typed(&mut tui, ":split<CR>:b1<CR>:w<CR>");
    assert!(other.started());
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    let before = current_window(&host);
    assert!(!matches!(typed(&mut tui, "<C-c>:q!<CR>"), Step::Quit(_)));
    assert_ne!(current_window(&host), before);
    assert_eq!(saving(&host), running);
    assert_eq!(lines(&mut tui)[0], "before");
    let during = super::said(&mut tui);
    assert!(!during.contains("Busy"), "{during}");
    other.complete(Ok(()));
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(saving(&host).sequence, running.sequence);
    assert_eq!(saving(&host).phase, "done");
    assert_eq!(other.bytes(), b"ysecond\n");
    assert_eq!(source.bytes(), b"before\n");
}

#[test]
fn a_forced_exit_while_capture_replies_are_outstanding_keeps_its_code() {
    let (_rig, source, host, mut tui) = fixture("quit-held-capture");
    let _frame = host.wire().frame_scope();
    typed(&mut tui, "ix<Esc>:w<CR>");
    capture(&host, &source);
    assert_eq!(saving(&host).phase, "running");
    assert_eq!(typed(&mut tui, "<C-c>:cq<CR>"), Step::Quit(1));
}

#[test]
fn a_split_can_close_without_waiting_for_the_capture_reply() {
    let (_rig, source, host, mut tui) = fixture("split-held-capture");
    typed(&mut tui, "ix<Esc>:split<CR>");
    let before = current_window(&host);
    let _frame = host.wire().frame_scope();
    typed(&mut tui, ":w<CR>");
    capture(&host, &source);
    let running = saving(&host);
    assert_eq!(running.phase, "running");
    assert!(!matches!(typed(&mut tui, "<C-c>ZQ"), Step::Quit(_)));
    assert_ne!(current_window(&host), before);
    assert_eq!(saving(&host), running);
    source.complete(Ok(()));
    for _ in 0..1024 {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        if saving(&host).phase != "running" {
            break;
        }
    }
    let saved = saving(&host);
    assert_eq!(saved.sequence, running.sequence);
    assert_eq!(saved.phase, "done");
    assert_eq!(source.bytes(), b"xbefore\n");
}

fn capture(host: &super::Host, source: &super::SaveSource) {
    for _ in 0..128 {
        host.poll_owned();
        host.serve();
        if source.started() {
            break;
        }
    }
    assert!(source.started());
}

/// `other` is shown. `file` was saved, or is still being saved after a
/// Ctrl-C, and has a change that the save did not take.
fn changed_after_a_save(running: bool) -> Scene {
    let mut scene = Scene::new("ix<Esc>");
    scene.keys(":w<CR>");
    scene.settle();
    scene.keys(":b0<CR>iy<Esc>:w<CR>");
    if running {
        scene.keys("<C-c>");
    } else {
        scene.disk[0].complete(Ok(()));
        scene.turn();
    }
    scene.keys("iNEW<Esc>:b1<CR>");
    scene
}

/// Changes made after Ctrl-C are in no write, so each way out asks for
/// them as it does when no save runs.
#[test]
fn newer_changes_of_a_file_still_being_saved_are_asked_about() {
    for (quit, warning) in [
        (":q!<CR>", "E162:"),
        ("ZQ", "E162:"),
        (":qa<CR>", "E162:"),
        (":bd 0<CR>", "E89:"),
    ] {
        for running in [false, true] {
            let case = format!("{quit} running={running}");
            let mut scene = changed_after_a_save(running);
            scene.keys(quit);
            assert_eq!(scene.left, None, "{case}");
            scene.turn();
            let said = super::said(&mut scene.tui);
            assert!(said.starts_with(warning), "{case}: {said}");
        }
    }
}

#[test]
fn newer_changes_of_the_shown_file_stop_a_plain_quit_and_a_reload() {
    for keys in [":q<CR>", ":qa<CR>", ":e<CR>"] {
        let mut scene = Scene::new("");
        scene.keys(":w<CR><C-c>iNEW<Esc>");
        scene.keys(keys);
        assert_eq!(scene.left, None, "{keys}");
        let said = super::said(&mut scene.tui);
        assert!(said.starts_with("E37:"), "{keys}: {said}");
        assert_eq!(lines(&mut scene.tui)[0], "NEWysecond", "{keys}");
        if scene.disk[1].started() {
            scene.disk[1].complete(Ok(()));
        }
    }
}

/// `:q!` in a split gives up the newer changes, and no later quit asks
/// for them, before the write has ended or after it.
#[test]
fn changes_that_a_forced_quit_gave_up_are_not_asked_about_again() {
    for ended in [false, true] {
        let mut scene = Scene::new("");
        scene.keys(":split<CR>:b0<CR><C-w>w:w<CR><C-c>iNEW<Esc>:q!<CR>");
        assert_eq!(scene.left, None, "{ended}");
        assert_eq!(lines(&mut scene.tui)[0], "before", "{ended}");
        if ended {
            scene.settle();
            assert_eq!(scene.saved(), [false, true]);
        }
        scene.keys(if ended { ":q<CR>" } else { ":q!<CR>" });
        assert_eq!(scene.left, Some(0), "{ended}");
    }
}

/// The write that a forced quit relied on failed: the text is nowhere.
#[test]
fn a_failed_write_brings_back_the_question_about_a_given_up_file() {
    let mut scene = Scene::new("");
    scene.keys(":split<CR>:b0<CR><C-w>w:w<CR><C-c>iNEW<Esc>:q!<CR>");
    scene.result = Err(Error::Denied);
    scene.settle();
    scene.keys(":q!<CR>");
    assert_eq!(scene.left, None);
    assert!(super::said(&mut scene.tui).starts_with("E162:"));
}

/// Its bytes are on their way to the disk, so it cannot be discarded.
#[test]
fn a_file_still_being_saved_cannot_be_deleted_by_force() {
    let mut scene = Scene::new("");
    scene.keys(":w<CR><C-c>:bd!<CR>");
    let said = super::said(&mut scene.tui);
    assert!(said.starts_with("Cannot discard while"), "{said}");
    assert_eq!(lines(&mut scene.tui)[0], "ysecond");
    // Another file is no part of that write.
    scene.keys(":b0<CR>ix<Esc>:bd!<CR>");
    let said = super::said(&mut scene.tui);
    assert!(!said.starts_with("Cannot discard while"), "{said}");
}

/// What the editor says once it has left with `keys` during a let-go
/// write that ends like this after three looks.
fn told_after_leaving(keys: &str, end: Result<(), Error>) -> Option<String> {
    let mut scene = Scene::new(":b1<CR>:bd 0<CR>");
    scene.keys(":w<CR><C-c>");
    scene.keys(keys);
    assert!(scene.left.is_some(), "{keys}");
    let mut looks = 0;
    let line = scene.editor.finish_save(&scene.host.own(), || {
        looks += 1;
        (looks == 3).then(|| scene.disk[1].complete(end));
        true
    });
    assert_eq!(looks, 3, "{keys}");
    line
}

/// Nobody is left to read the row, so the caller gets the line.
#[test]
fn a_let_go_write_that_ends_after_the_editor_left_is_told() {
    let name = "\"module/second/file\"";
    let failed = "E212: Can't open file for writing: Denied";
    let failed = format!("not written: {name}: {failed}");
    for keys in [":q!<CR>", "ZQ", ":qa!<CR>", ":cq<CR>"] {
        assert_eq!(told_after_leaving(keys, Ok(())), None, "{keys}");
        let line = told_after_leaving(keys, Err(Error::Denied));
        assert_eq!(line.as_ref(), Some(&failed), "{keys}");
    }
    let mut scene = Scene::new("");
    scene.keys(":w<CR><C-c>ZQ");
    let line = scene.editor.finish_save(&scene.host.own(), || false);
    assert_eq!(line, Some(format!("still saving {name}")));
}

/// What the editor says after it has left with no write running.
fn told_at_once(scene: &Scene) -> Option<String> {
    let wait = || panic!("no write is left to wait for");
    scene.editor.finish_save(&scene.host.own(), wait)
}

/// The row had the failure, for how long nobody knows.
#[test]
fn a_failed_save_is_told_after_leaving_until_its_file_lands() {
    let name = "not written: \"module/second/file\": E212: ";
    for keys in [":q!<CR>", ":qa!<CR>", ":cq<CR>", "ZQ"] {
        for first in [":w<CR>", ":w<CR><C-c>"] {
            let mut scene = Scene::new(":b1<CR>:bd 0<CR>");
            scene.keys(first);
            scene.disk[1].complete(Err(Error::Denied));
            scene.turn();
            scene.tui.frame(80, 24).unwrap();
            // Another file that lands takes nothing back.
            scene.keys(":w copy<CR>");
            scene.settle();
            scene.keys(keys);
            assert_eq!(scene.left, Some(u8::from(keys == ":cq<CR>")));
            let line = told_at_once(&scene).expect(keys);
            assert!(line.starts_with(name), "{keys}: {line}");
            assert_eq!(line.matches("not written").count(), 1, "{line}");
        }
    }
    // It failed twice and reached the disk after all.
    let mut scene = Scene::new(":b1<CR>:bd 0<CR>");
    for result in [Err(Error::Denied), Err(Error::Denied), Ok(())] {
        scene.keys(":w<CR>");
        scene.disk[1].complete(result);
        scene.turn();
    }
    scene.keys(":q!<CR>");
    assert_eq!(scene.left, Some(0));
    assert_eq!(told_at_once(&scene), None);
}

/// A copy that failed has landed when its file has, by any spelling.
#[test]
fn a_failed_copy_lands_under_another_spelling() {
    use std::os::unix::fs::PermissionsExt as _;
    for (first, second, lands) in [
        ("ro/n", ":w ro/n<CR>", true),
        ("ro/n", ":w ./ro/n<CR>", true),
        ("ro/n", ":w /ro/n<CR>", true),
        ("/ro/n", ":w ro/../ro//n<CR>", true),
        ("ro/n", ":cd ro<CR>:w n<CR>", true),
        ("ro/n", ":w n<CR>", false),
        ("ro/n", ":w other/n<CR>", false),
        ("ro/n", ":cd other<CR>:w ro/n<CR>", false),
    ] {
        let mut scene = Scene::new("");
        scene.rig.file("plain", b"old\n");
        let dir = scene.rig.dir().join("ro");
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(scene.rig.dir().join("other")).unwrap();
        let mode = |bits| {
            let mode = std::fs::Permissions::from_mode(bits);
            std::fs::set_permissions(&dir, mode).unwrap();
        };
        scene.keys(":e plain<CR>");
        mode(0o555);
        scene.keys(&format!(":w {first}<CR>"));
        scene.settle();
        let said = super::said(&mut scene.tui);
        mode(0o755);
        assert!(said.starts_with("E212:"), "{first}: {said}");
        scene.keys(second);
        scene.settle();
        let said = super::said(&mut scene.tui);
        assert!(said.starts_with("written"), "{second}: {said}");
        scene.keys(":qa!<CR>");
        let line = told_at_once(&scene);
        assert_eq!(line.is_none(), lands, "{first} {second}: {line:?}");
    }
}

/// The same when the later save ends only after the editor has left.
#[test]
fn a_save_that_lands_after_leaving_takes_its_failure_back() {
    for end in [Ok(()), Err(Error::Denied)] {
        let mut scene = Scene::new(":b1<CR>:bd 0<CR>");
        scene.keys(":w<CR>");
        scene.disk[1].complete(Err(Error::Denied));
        scene.turn();
        scene.keys(":w<CR><C-c>:q!<CR>");
        assert_eq!(scene.left, Some(0));
        let ctx = scene.host.own();
        let line = scene.editor.finish_save(&ctx, || {
            scene.disk[1].complete(end);
            true
        });
        let lines = line.map_or(0, |line| line.lines().count());
        assert_eq!(lines, usize::from(end.is_err()), "{end:?}");
    }
}

/// A write that is only refused leaves with the code of the quit, though
/// its answer comes as late as a failure does.
#[test]
fn a_refused_write_is_no_failed_save() {
    use std::os::unix::fs::PermissionsExt as _;
    for refusal in ["E505:", "\"plain\" WARNING:"] {
        let mut scene = Scene::new("");
        scene.rig.file("plain", b"old\n");
        scene.keys(":e plain<CR>ix<Esc>");
        if refusal == "E505:" {
            let mode = std::fs::Permissions::from_mode(0o444);
            let path = scene.rig.dir().join("plain");
            std::fs::set_permissions(path, mode).unwrap();
        } else {
            scene.rig.file("plain", b"theirs\n");
        }
        scene.keys(":w<CR>");
        scene.settle();
        let said = super::said(&mut scene.tui);
        assert!(said.starts_with(refusal), "{said}");
        scene.keys(":qa!<CR>");
        assert_eq!(scene.left, Some(0), "{refusal}");
        assert_eq!(told_at_once(&scene), None, "{refusal}");
    }
}

/// A signal ends the editor during a write that nobody has let go.
#[test]
fn a_write_that_a_signal_leaves_behind_is_told_when_it_fails() {
    for end in [Ok(()), Err(Error::Denied)] {
        let mut scene = Scene::new("");
        scene.keys(":w<CR>");
        let ctx = scene.host.own();
        let line = scene.editor.finish_save(&ctx, || {
            scene.disk[1].complete(end);
            false
        });
        assert_eq!(line.is_some(), end.is_err(), "{line:?}");
    }
}

/// `other` in Hex, with a change newer than its let-go write.
fn mounted_during_a_let_go_write(before: &str) -> Scene {
    let mut scene = Scene::new(before);
    scene.rig.load("hex", reovim_module_hex::boot("")).unwrap();
    scene.keys(":mount hex<CR>10lrA:w<CR>");
    assert!(scene.disk[1].started());
    scene.keys("<C-c>rB");
    scene
}

/// The view is the text being written, so it cannot be discarded yet.
#[test]
fn a_forced_quit_keeps_the_split_of_a_view_still_being_saved() {
    let mut scene = mounted_during_a_let_go_write(":split<CR>");
    let before = current_window(&scene.host);
    scene.keys(":q!<CR>");
    let said = super::said(&mut scene.tui);
    assert!(said.starts_with("Cannot discard while"), "{said}");
    scene.settle();
    assert_eq!(super::said(&mut scene.tui), "written");
    assert_eq!(current_window(&scene.host), before);
    scene.keys(":q!<CR>");
    assert_ne!(current_window(&scene.host), before);
}

#[test]
fn a_forced_quit_can_show_the_next_file_during_the_write_of_a_view() {
    let mut scene = mounted_during_a_let_go_write("ix<Esc>");
    scene.keys(":q!<CR>");
    assert_eq!(scene.left, None);
    assert_eq!(lines(&mut scene.tui)[0], "xbefore");
}

#[test]
#[should_panic(expected = "save batch 1 did not complete")]
fn a_write_that_never_ends_fails_the_wait_for_it() {
    let (_rig, _source, host, mut tui) = fixture("never-ends");
    typed(&mut tui, "ix<Esc>:w<CR>");
    let limit = std::time::Duration::from_millis(100);
    reovim_rig::finish_write_within(&host, &mut tui, 0, limit);
}
