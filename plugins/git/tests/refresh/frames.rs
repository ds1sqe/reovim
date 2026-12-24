//! Only a Changed step can put a newly completed comparison on screen.

use super::*;
use reovim_client_tui::{Frame, Step};
use scene::commit;

fn shown(scene: &mut Scene) -> Frame {
    let drawn = frame(&mut scene.tui);
    assert_eq!(scene.tui.tick(), Ok(Step::Same));
    drawn
}

// Exercise a complete comparison with no key, including the turn after
// publication. An optional earlier frame models a key during the query.
fn idle(scene: &mut Scene, during: bool) -> Vec<Frame> {
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    scene.now += 2_000_000_000;
    let host = scene.host.clone();
    let ctx = host.calls(scene.module);
    scene.service.tick(&ctx, scene.now).unwrap();
    let work = Comparison::started(scene, scene.tui.over().unwrap());
    if during {
        let _ = frame(&mut scene.tui);
    }
    let mut frames = Vec::new();
    while !work.published() {
        assert!(Instant::now() < until, "Git did not publish");
        scene.service.tick(&ctx, scene.now).unwrap();
        match scene.tui.tick().unwrap() {
            Step::Changed => frames.push(frame(&mut scene.tui)),
            Step::Same => {}
            Step::Quit(code) => panic!("unexpected exit {code}"),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(scene.tui.tick(), Ok(Step::Same));
    frames
}

fn changed(scene: &mut Scene, row: &str) {
    let frames = idle(scene, false);
    let [drawn] = frames.as_slice() else {
        panic!("expected one frame for {row}, got {}", frames.len());
    };
    assert_eq!(drawn.lines[0].trim(), row);
}

#[test]
fn an_in_flight_comparison_never_requests_a_repeat_frame() {
    let mut scene = Scene::new("git-in-flight-frame", b"old\n", b"new\n");
    scene.settle();
    assert_eq!(shown(&mut scene).lines[0].trim(), "~new");
    assert_eq!(idle(&mut scene, true).len(), 0);
}

#[test]
fn a_new_patch_with_identical_marks_does_not_draw() {
    let mut scene = Scene::new("git-same-signs", b"old\n", b"new\n");
    scene.settle();
    assert_eq!(shown(&mut scene).lines[0].trim(), "~new");
    scene.rig.file("file", b"unrelated index text\n");
    git(&scene.rig, &["add", "file"]);
    assert_eq!(idle(&mut scene, false).len(), 0);
    scene.command("GitPreviewHunk");
    // One read holds this patch. The next reaches its end.
    scene.tick();
    scene.tick();
    let messages = scene.notices();
    assert!(messages.iter().any(|n| n.contains("-unrelated index text")));
    assert!(scene.requests.borrow().is_empty());
}

#[test]
fn only_the_finished_sign_change_wakes_the_screen() {
    let mut scene = Scene::new("git-outside-index", b"old\n", b"new\n");
    assert_eq!(shown(&mut scene).lines[0].trim(), "new");
    changed(&mut scene, "~new");
    git(&scene.rig, &["add", "file"]);
    changed(&mut scene, "new");
    git(&scene.rig, &["rm", "--cached", "file"]);
    changed(&mut scene, "+new");
    commit(&scene.rig, "staged by another program");
    changed(&mut scene, "new");
    let ctx = scene.host.own();
    let over = ops::lookup(&ctx, scene.tui.over().unwrap(), "over").unwrap();
    let buffer = reovim_sdk::decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    scene.rig.client().write_all(buffer, b"external\n".to_vec()).unwrap();
    // The second Client changed the server Buffer. The local draft stays
    // put, and only the comparison of that new revision can add the sign.
    assert_eq!(scene.tui.tick(), Ok(Step::Same));
    changed(&mut scene, "~new");
}

/// The other window has the focus, and no key asks for a frame.
#[test]
fn marks_of_a_window_without_the_focus_leave_the_screen() {
    let mut scene = scene::plans("git-other-window", 2);
    let first = scene.tui.over().unwrap();
    scene.settle();
    scene.command("split p1");
    scene.command("set nofocuscolumns");
    scene.settle();
    let marked = |frame: &Frame, row: &str| {
        frame.lines.iter().any(|line| line.trim() == row)
    };
    let mut screen = shown(&mut scene);
    assert!(
        marked(&screen, "~plan 0") && marked(&screen, "~plan 1"),
        "{:?}",
        screen.lines
    );
    git(&scene.rig, &["add", "p0"]);
    scene.now += 2_000_000_000;
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while !scene.signs_for(first).is_empty() {
        assert!(Instant::now() < until, "Git did not publish");
        let ctx = scene.host.calls(scene.module);
        scene.service.tick(&ctx, scene.now).unwrap();
        if scene.tui.tick() == Ok(Step::Changed) {
            screen = frame(&mut scene.tui);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(marked(&screen, "plan 0"), "{:?}", screen.lines);
    assert!(marked(&screen, "~plan 1"), "{:?}", screen.lines);
}

#[test]
fn an_outside_edit_moving_a_sign_refreshes_its_new_row() {
    let mut scene = Scene::new("git-moved-sign", b"old\nb\n", b"a\nb\n");
    scene.settle();
    assert_eq!(shown(&mut scene).lines[0].trim(), "~a");
    scene.rig.file("file", b"a\nchanged by another program\n");
    git(&scene.rig, &["add", "file"]);
    let frames = idle(&mut scene, false);
    let [drawn] = frames.as_slice() else {
        panic!("expected the changed marks once, got {}", frames.len());
    };
    assert_eq!(drawn.lines[0].trim(), "a");
    assert_eq!(drawn.lines[1].trim(), "~b");
}

#[test]
fn leaving_a_repository_only_wakes_a_view_that_lost_signs() {
    for (name, initial, step) in [
        ("git-leave-signed", "old\n", Step::Changed),
        ("git-leave-clean", "new\n", Step::Same),
    ] {
        let mut scene = Scene::new(name, initial.as_bytes(), b"new\n");
        scene.settle();
        let prior = shown(&mut scene);
        assert_eq!(prior.lines[0].contains("~new"), step == Step::Changed);
        let path = scene.rig.dir();
        std::fs::rename(path.join(".git"), path.join("retired")).unwrap();
        scene.now += 2_000_000_000;
        let ctx = scene.host.calls(scene.module);
        scene.service.tick(&ctx, scene.now).unwrap();
        let work = Comparison::started(&scene, scene.tui.over().unwrap());
        let deadline = Instant::now() + reovim_rig::DISK_WAIT;
        while !work.closed() {
            assert!(Instant::now() < deadline);
            scene.service.tick(&ctx, scene.now).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(scene.tui.tick(), Ok(step));
        assert_eq!(shown(&mut scene).lines[0].trim(), "new");
    }
}

#[test]
fn a_mark_can_leave_the_requested_bytes_without_changing_its_line() {
    let mut scene = Scene::new("git-sign-offset", b"a\nb\n", b"a\nc\n");
    scene.settle();
    let draft = scene.tui.over().unwrap();
    assert_eq!(scene.signs_through(draft, 2), [(1, "~".into())]);
    assert_eq!(shown(&mut scene).lines[1].trim(), "~c");

    let ctx = scene.host.own();
    let over = ops::lookup(&ctx, draft, "over").unwrap();
    let buffer = reovim_sdk::decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    scene.rig.file("file", b"long prefix\nb\n");
    git(&scene.rig, &["add", "file"]);
    let mut peer = scene.rig.client();
    peer.write_all(buffer, b"long prefix\nc\n".to_vec()).unwrap();
    assert_eq!(scene.tui.tick(), Ok(Step::Same));
    let frames = idle(&mut scene, false);
    let [drawn] = frames.as_slice() else {
        panic!("expected the clipped sign to leave the old byte range");
    };
    assert_eq!(drawn.lines[1].trim(), "c");
    assert_eq!(scene.signs_through(draft, 2), []);
    assert_eq!(scene.signs_for(draft), [(1, "~".into())]);
}
