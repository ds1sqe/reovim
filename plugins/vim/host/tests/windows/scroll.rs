//! Scroll policy and commands through the public Client resources.

use super::{ROOT, Windows, cell, common, ops, read_current};
use reovim_client_api::windows::pointer_rows;
use reovim_kernel_interface::{Calls, Error, Rights};
use std::fmt::Write;

pub fn packet(
    row: i64,
    col: i64,
    action: u8,
    dy: i64,
) -> reovim_client_api::windows::pointer::Event {
    reovim_client_api::windows::pointer::Event {
        seq: 0,
        when: 0,
        source: ROOT,
        window: ROOT,
        mapping: 0,
        row,
        col,
        action,
        button: u8::from(action == 1),
        modifiers: 0,
        dy,
        dx: 0,
        host_momentum: false,
    }
}

#[test]
fn pointer_click_focuses_and_places_in_a_split() {
    let (it, mut tui) = Windows::with_tui("pointer-split-click");
    let other = it.split();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, other);
    tui.pointer(packet(1, 2, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).cursor, 8);
    assert_eq!(it.view(other).cursor, 0);
}

#[test]
fn wheel_moves_unfocused_window_and_combines_adjacent_packets() {
    let (it, mut tui) = Windows::with_tui("pointer-unfocused-wheel");
    let text = long_text();
    it.rig.file("long", text.as_bytes());
    common::completed(&it.host, &mut tui, ":edit long<CR>");
    let other = it.split();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    for _ in 0..4 {
        tui.pointer(packet(1, 2, 3, 3)).unwrap();
    }
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, other);
    assert_eq!(
        it.view(it.first).top,
        u64::try_from(text.find("line-012").unwrap()).unwrap()
    );
    assert_eq!(it.view(other).top, 0);
}

#[test]
fn separator_drag_moves_one_cell_and_keeps_descendant_shares() {
    let (it, mut tui) = Windows::with_tui("pointer-separator-drag");
    let second = it.split();
    it.focus(it.first);
    let third = it.split();
    it.focus(second);
    let fourth = it.split();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let tab = it.api(read_current).unwrap().tab;
    let tab: reovim_client_api::windows::tabs::Tab =
        reovim_sdk::decode(&ops::bytes(&it.host.own(), tab).unwrap()).unwrap();
    let root = tab.root;
    let before = it.api(|c| c.node(root)).unwrap();
    let left = it.api(|c| c.node(before.first)).unwrap();
    let right = it.api(|c| c.node(before.second)).unwrap();
    assert_eq!((left.axis, right.axis), (1, 1));
    let first =
        i64::try_from((79 * before.share).div_ceil(before.total)).unwrap();
    tui.pointer(packet(1, first, 1, 0)).unwrap();
    let mut drag = packet(1, first + 1, 0, 0);
    drag.button = 1;
    tui.pointer(drag).unwrap();
    tui.tick().unwrap();
    let after = it.api(|c| c.node(root)).unwrap();
    assert_eq!(
        (after.share, after.total),
        (u64::try_from(first + 1).unwrap(), 79)
    );
    let left_after = it.api(|c| c.node(before.first)).unwrap();
    let right_after = it.api(|c| c.node(before.second)).unwrap();
    assert_eq!((left_after.share, left_after.total), (left.share, left.total));
    assert_eq!(
        (right_after.share, right_after.total),
        (right.share, right.total)
    );
    assert_eq!(it.api(read_current).unwrap().window, fourth);
    assert_ne!(third, fourth);
    tui.pointer(packet(1, first + 1, 2, 0)).unwrap();
    tui.frame(160, 23).unwrap();
    let edge =
        i64::try_from((159 * after.share).div_ceil(after.total)).unwrap();
    tui.pointer(packet(1, edge, 1, 0)).unwrap();
    let mut drag = packet(1, edge + 1, 0, 0);
    drag.button = 1;
    tui.pointer(drag).unwrap();
    let resized = it.api(|c| c.node(root)).unwrap();
    assert_eq!(
        (resized.share, resized.total),
        (u64::try_from(edge + 1).unwrap(), 159)
    );
    tui.pointer(packet(1, edge + 1, 2, 0)).unwrap();
    let tiny = tui.frame(1, 1).unwrap();
    assert_eq!(tiny.cursor, (0, 0));
}

#[test]
fn float_pointer_eligibility_and_keyboard_focus_are_independent() {
    let (it, mut tui) = Windows::with_tui("pointer-float-policy");
    let added = it.split();
    let mut placement = reovim_client_api::windows::windows::Float {
        window: added,
        anchor: reovim_client_api::NONE,
        at: 0,
        corner: 0,
        row: 2,
        col: 3,
        width: 12,
        height: 4,
        z: 50,
        focusable: false,
        mouse: true,
    };
    it.api(|c| c.floating(placement.clone())).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(3, 5, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(added).cursor, 8);
    assert_eq!(it.view(it.first).cursor, 0);
    tui.pointer(packet(3, 5, 2, 0)).unwrap();
    placement.mouse = false;
    it.api(|c| c.floating(placement.clone())).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(3, 4, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.view(it.first).cursor, 21);
    assert_eq!(it.view(added).cursor, 8);
    tui.pointer(packet(3, 4, 2, 0)).unwrap();
    placement.focusable = true;
    placement.mouse = true;
    it.api(|c| c.floating(placement)).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(2, 4, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, added);
    assert_eq!(it.view(added).cursor, 1);
}

#[test]
fn scrollbar_seek_and_drag_apply_through_the_ordered_stream() {
    let (it, mut tui) = Windows::with_tui("pointer-scrollbar-delivery");
    let text = long_text();
    it.rig.file("long", text.as_bytes());
    common::completed(&it.host, &mut tui, ":edit long<CR>");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(10, 79, 1, 0)).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let middle = it.view(it.first).top;
    assert!(middle > 0 && middle < 78 * 9);
    let mut drag = packet(21, 79, 0, 0);
    drag.button = 1;
    tui.pointer(drag).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.view(it.first).top, 78 * 9);
    tui.pointer(packet(21, 79, 2, 0)).unwrap();
}

#[test]
fn scrollbar_burst_retains_the_latest_seek_before_release() {
    let (it, mut tui) = Windows::with_tui("pointer-scrollbar-burst");
    it.rig.file("long", long_text().as_bytes());
    common::completed(&it.host, &mut tui, ":edit long<CR>");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(10, 79, 1, 0)).unwrap();
    let mut drag = packet(21, 79, 0, 0);
    drag.button = 1;
    tui.pointer(drag).unwrap();
    tui.pointer(packet(21, 79, 2, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.view(it.first).top, 78 * 9);
}

#[test]
fn kinetic_scrolling_is_opt_in_bounded_and_cancelled_by_a_key() {
    let (it, mut tui) = Windows::with_tui("pointer-kinetic-policy");
    it.rig.file("long", long_text().as_bytes());
    common::completed(&it.host, &mut tui, ":edit long<CR>:set kinetic?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("kinetic: off"));
    tui.pointer(packet(1, 2, 3, 8)).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    assert_eq!(tui.wait_ms(100).unwrap(), 100);
    common::completed(&it.host, &mut tui, ":set kinetic<CR>");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(1, 2, 3, 8)).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let initial = it.view(it.first).top;
    assert!(tui.wait_ms(100).unwrap() <= 16);
    std::thread::sleep(std::time::Duration::from_millis(20));
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let decayed = it.view(it.first).top;
    assert_eq!(decayed - initial, 4 * 9);
    common::completed(&it.host, &mut tui, "<Esc>");
    std::thread::sleep(std::time::Duration::from_millis(20));
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    assert_eq!(it.view(it.first).top, decayed);
    assert_eq!(tui.wait_ms(100).unwrap(), 100);
    common::completed(&it.host, &mut tui, ":set kinetic& kinetic?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("kinetic: off"));
}

#[test]
fn host_momentum_does_not_start_a_second_animation() {
    let (it, mut tui) = Windows::with_tui("pointer-host-momentum");
    it.rig.file("long", long_text().as_bytes());
    common::completed(&it.host, &mut tui, ":edit long<CR>:set kinetic<CR>");
    tui.frame(80, 23).unwrap();
    let mut event = packet(1, 2, 3, 8);
    event.host_momentum = true;
    tui.pointer(event).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    assert_eq!(it.view(it.first).top, 8 * 9);
    assert_eq!(tui.wait_ms(100).unwrap(), 100);
}

#[test]
fn stale_pointer_and_closed_capture_do_not_retarget_the_current_window() {
    let (it, mut tui) = Windows::with_tui("pointer-stale-and-gone");
    it.typed("j");
    let before = it.view(it.first).cursor;
    tui.pointer(packet(2, 2, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.view(it.first).cursor, before);
    tui.pointer(packet(2, 2, 2, 0)).unwrap();
    let other = it.split();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(1, 60, 1, 0)).unwrap();
    tui.tick().unwrap();
    it.api(|c| c.close(other)).unwrap();
    let cursor = it.view(it.first).cursor;
    let mut moved = packet(1, 2, 0, 0);
    moved.button = 1;
    tui.pointer(moved).unwrap();
    tui.pointer(packet(1, 2, 2, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.view(it.first).cursor, cursor);
}

fn mapped<T>(
    it: &Windows,
    run: impl FnOnce(&mut pointer_rows::Call<'_, &dyn Calls>) -> T,
) -> T {
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, it.first, "layout").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let result = run(&mut pointer_rows::Call(&mut calls, h));
    ops::close(&ctx, h).unwrap();
    result
}

fn read_metrics(
    call: &mut pointer_rows::Call<'_, &dyn Calls>,
) -> Result<pointer_rows::Metrics, Error> {
    call.metrics()
}

#[test]
fn painted_pointer_mapping_refuses_stale_views_and_reuses_unchanged_frames() {
    let (it, mut tui) = Windows::with_tui("pointer-painted-stamp");
    let before = mapped(&it, read_metrics).unwrap();
    assert_eq!((before.top, before.visible, before.total), (0, 4, 4));
    let hit = pointer_rows::Hit { stamp: before.stamp.clone(), row: 1, col: 2 };
    assert_eq!(mapped(&it, |call| call.hit(hit.clone())).unwrap().cursor, 8);
    it.typed("j");
    assert_eq!(mapped(&it, |call| call.hit(hit)), Err(Error::Stale));
    assert_eq!(mapped(&it, read_metrics), Err(Error::Stale));
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let after = mapped(&it, read_metrics).unwrap();
    assert!(after.stamp.mapping > before.stamp.mapping);
    tui.frame(80, 23).unwrap();
    assert_eq!(mapped(&it, read_metrics).unwrap(), after);
}

#[test]
fn pointer_scroll_and_seek_calculate_without_mutating_the_view() {
    let (it, _) = Windows::with_tui("pointer-scroll-calculation");
    let metrics = mapped(&it, read_metrics).unwrap();
    let scrolled = mapped(&it, |call| {
        call.scroll(pointer_rows::Scroll {
            stamp: metrics.stamp.clone(),
            delta: 2,
        })
    })
    .unwrap();
    assert_eq!((scrolled.cursor, scrolled.top), (11, 11));
    let end = mapped(&it, |call| {
        call.seek(pointer_rows::Seek { stamp: metrics.stamp, row: u64::MAX })
    })
    .unwrap();
    assert_eq!((end.cursor, end.top), (17, 17));
    assert_eq!(it.view(it.first).cursor, 0);
}

#[test]
fn pointer_hits_follow_wide_glyphs_tabs_wrap_and_gutters() {
    let (it, mut tui) = Windows::with_tui("pointer-cell-map");
    it.rig.file("b", "界a\tb\nnext\n".as_bytes());
    common::completed(&it.host, &mut tui, ":edit b<CR>");
    tui.frame(80, 23).unwrap();
    let metrics = mapped(&it, read_metrics).unwrap();
    for (col, cursor) in [(1, 0), (2, 3), (5, 4), (8, 5)] {
        let hit =
            pointer_rows::Hit { stamp: metrics.stamp.clone(), row: 0, col };
        assert_eq!(mapped(&it, |call| call.hit(hit)).unwrap().cursor, cursor);
    }
    let bar = pointer_rows::Hit { stamp: metrics.stamp, row: 0, col: 79 };
    assert_eq!(mapped(&it, |call| call.hit(bar)), Err(Error::Invalid));
    common::completed(&it.host, &mut tui, ":set wrap<CR>");
    tui.frame(8, 6).unwrap();
    let metrics = mapped(&it, read_metrics).unwrap();
    let wrapped = pointer_rows::Hit { stamp: metrics.stamp, row: 1, col: 2 };
    assert_eq!(mapped(&it, |call| call.hit(wrapped)).unwrap().cursor, 5);
    common::completed(&it.host, &mut tui, ":set nowrap nu<CR>");
    tui.frame(80, 23).unwrap();
    let metrics = mapped(&it, read_metrics).unwrap();
    let gutter = pointer_rows::Hit { stamp: metrics.stamp, row: 1, col: 0 };
    assert_eq!(mapped(&it, |call| call.hit(gutter)).unwrap().cursor, 7);
}

#[test]
fn scrollbar_reserves_width_and_tracks_the_actual_viewport() {
    let (it, mut tui) = Windows::with_tui("scrollbar-viewports");
    it.rig.file("b", b"abcdefghij\n");
    let source: String = (0..100).map(|_| "abcdefghij\n").collect();
    it.rig.file("c", source.as_bytes());
    common::completed(&it.host, &mut tui, ":set wrap<CR>:edit b<CR>");
    let short = tui.frame(8, 6).unwrap();
    assert_eq!(short.lines[0], "abcdefg");
    common::completed(&it.host, &mut tui, ":edit c<CR>");
    let long = tui.frame(8, 6).unwrap();
    assert!(long.lines[0].starts_with("abcdefg"));
    assert!(long.lines[0].ends_with('┃'));
    common::completed(&it.host, &mut tui, ":set nowrap<CR>50G");
    let middle = tui.frame(80, 23).unwrap();
    assert!(middle.lines[0].ends_with('│'));
    assert!(middle.lines.iter().any(|line| line.ends_with('┃')));
    common::completed(&it.host, &mut tui, "G");
    let end = tui.frame(80, 23).unwrap();
    assert!(
        end.lines[21].ends_with('┃'),
        "metrics={:?} frame={end:?}",
        mapped(&it, read_metrics)
    );
    common::completed(&it.host, &mut tui, ":set noscrollbar<CR>");
    assert!(
        tui.frame(80, 23)
            .unwrap()
            .lines
            .iter()
            .all(|line| !line.ends_with('┃') && !line.ends_with('│'))
    );
}

#[test]
fn scrollbar_setting_query_and_reset_share_the_client_cell() {
    let (it, mut tui) = Windows::with_tui("scrollbar-setting");
    let ctx = it.host.own();
    let option =
        cell::resolve(&ctx, ROOT, "/self/dev/display/0/options/scrollbar")
            .unwrap();
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"1\n");
    common::completed(&it.host, &mut tui, ":set noscrollbar<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"0\n");
    common::completed(&it.host, &mut tui, ":set scrollbar?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("scrollbar: off"));
    common::completed(&it.host, &mut tui, ":set scrollbar&<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"1\n");
    common::completed(&it.host, &mut tui, ":set scrollbar?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("scrollbar: on"));
    assert!(
        reovim_plugin_vim::options("noscroll")
            .iter()
            .any(|option| option == "noscrollbar")
    );
}

#[test]
fn pending_draft_edits_invalidate_the_painted_mapping_before_sync() {
    use reovim_client_api::draft;
    use reovim_text_api::{history, text};
    let (it, _) = Windows::with_tui("pointer-draft-generation");
    let ctx = it.host.own();
    let over = it.view(it.first).over;
    let h = ctx.open(over, Rights::READ.union(Rights::WRITE)).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let head = history::Call(&mut calls, h).tree().unwrap().head;
    assert_eq!(mapped(&it, read_metrics).unwrap().stamp.head, head);
    let generation = draft::Call(&mut calls, h).generation().unwrap();
    text::Call(&mut calls, h)
        .replace(text::Edit { at: 0, len: 1, text: "z".into() })
        .unwrap();
    assert!(draft::Call(&mut calls, h).generation().unwrap() > generation);
    assert_eq!(mapped(&it, read_metrics), Err(Error::Stale));
    ops::close(&ctx, h).unwrap();
}

#[test]
fn lossy_text_does_not_guess_a_pointer_source_byte() {
    let (it, mut tui) = Windows::with_tui("pointer-invalid-source");
    it.rig.file("invalid", &[255, b'a', b'\n']);
    common::completed(&it.host, &mut tui, ":edit invalid<CR>");
    tui.frame(80, 23).unwrap();
    assert_eq!(mapped(&it, read_metrics), Err(Error::Invalid));
}

fn long_text() -> String {
    (0..100).fold(String::new(), |mut text, i| {
        writeln!(text, "line-{i:03}").unwrap();
        text
    })
}

#[test]
fn sideways_wheel_preserves_focus_and_other_window_offset() {
    let (it, mut tui) = Windows::with_tui("side-wheel-split");
    let text = format!("{}END\n", "0123456789".repeat(10));
    it.rig.file("wide", text.as_bytes());
    common::completed(&it.host, &mut tui, ":edit wide<CR>:set siso=0<CR>");
    let active = it.split();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    let mut wheel = packet(0, 2, 3, 0);
    wheel.dx = 11;
    tui.pointer(wheel).unwrap();
    tui.tick().unwrap();
    let shown = tui.frame(80, 23).unwrap();
    assert!(shown.lines[0].starts_with("‹23456789"), "{shown:?}");
    assert!(shown.lines[0].contains("│0123456789"), "{shown:?}");
    assert_eq!(it.api(read_current).unwrap().window, active);
    assert_eq!(it.view(active).cursor, 0);
    assert_eq!(it.view(it.first).cursor, 12);
}

#[test]
fn click_settles_a_typed_binding_in_its_original_window() {
    for col in [2, 60] {
        let (it, mut tui) = Windows::with_tui("pointer-binding");
        let other = it.split();
        common::completed(&it.host, &mut tui, ":set tm=4294967295<CR>");
        it.editor.line(&it.host.own(), "bind <Leader>q set nu").unwrap();
        common::completed(&it.host, &mut tui, "<Space>q");
        tui.frame(80, 23).unwrap();
        tui.pointer(packet(1, col, 1, 0)).unwrap();
        tui.tick().unwrap();
        assert!(super::options(&it, other).number, "click at {col}");
        assert!(!super::options(&it, it.first).number);
    }
}

#[test]
fn click_during_a_bound_write_explains_why_focus_stayed() {
    let (it, mut tui) = Windows::with_tui("pointer-bound-write");
    let original = it.split();
    let ctx = it.host.own();
    it.editor.line(&ctx, "bind <Leader>s write").unwrap();
    it.editor.line(&ctx, "bind <Leader>sa wall").unwrap();
    common::completed(&it.host, &mut tui, ":set tm=4294967295<CR>ix<Esc>");
    common::completed(&it.host, &mut tui, "<Space>s");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(1, 2, 1, 0)).unwrap();
    common::settled(&it.host, &mut tui);
    assert_eq!(it.rig.disk("a"), b"xalpha\nbeta\ngamma\ndelta\n");
    assert_eq!(it.api(read_current).unwrap().window, original);
    let row = tui.frame(80, 23).unwrap().status;
    assert!(row.contains("Window switch refused during write"), "{row}");
    let stream = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let entries = reovim_client_region::messages::parse(
        &ops::bytes(&ctx, stream).unwrap(),
    )
    .unwrap();
    assert!(entries.iter().any(|entry| entry.text == "written"));
}

#[test]
fn click_ends_a_pure_leader_prefix_before_q_in_the_second_window() {
    let (it, mut tui) = Windows::with_tui("pointer-pure-prefix");
    it.split();
    bind_leader_q(&it);
    common::completed(&it.host, &mut tui, "<Space>");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(1, 2, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, "q");
    assert!(!super::options(&it, it.first).number);
    common::completed(&it.host, &mut tui, "a");
    assert_eq!(common::cat(&it.host, "recording"), "a\n");
}

fn bind_leader_q(it: &Windows) {
    let ctx = it.host.own();
    it.editor.line(&ctx, "bind <Leader>qa").unwrap();
    it.editor.line(&ctx, "bind <Leader>q set nu").unwrap();
}

#[test]
fn click_ends_a_pure_leader_prefix_on_the_scrollbar() {
    let (it, mut tui) = Windows::with_tui("pointer-scrollbar-prefix");
    it.rig.file("long", long_text().as_bytes());
    bind_leader_q(&it);
    common::completed(&it.host, &mut tui, ":edit long<CR><Space>");
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(10, 79, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert!(it.view(it.first).top > 0);
    common::completed(&it.host, &mut tui, "q");
    assert!(!super::options(&it, it.first).number);
    common::completed(&it.host, &mut tui, "a");
    assert_eq!(common::cat(&it.host, "recording"), "a\n");
}

#[test]
fn click_during_plain_write_keeps_focus_and_a_save_error_takes_priority() {
    let (it, mut tui) = Windows::with_tui("pointer-plain-write");
    let controlled = super::SaveSource::new(b"before\n");
    it.rig.load("controlled", controlled.booted()).unwrap();
    let target =
        cell::resolve(&it.host.own(), ROOT, "/module/controlled/file").unwrap();
    it.api(|call| {
        call.show(super::windows::Show {
            window: it.first,
            ask: super::open::Ask {
                target,
                plugin: "vim".into(),
                ..super::empty()
            },
        })
    })
    .unwrap();
    let original = it.split();
    common::completed(&it.host, &mut tui, "ix<Esc>");
    tui.frame(80, 23).unwrap();
    reovim_rig::typed(&mut tui, ":w<CR>");
    assert!(controlled.started());
    tui.pointer(packet(1, 2, 1, 0)).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, original);
    assert_eq!(it.editor.message(), "Window switch refused during write");
    controlled.complete(Err(Error::Denied));
    common::settled(&it.host, &mut tui);
    assert_eq!(
        it.editor.message(),
        "E212: Can't open file for writing: Denied"
    );
}

/// A window of 22 rows on a hundred lines, after `keys`: each part of
/// them is typed on a painted frame.
fn scrolled(name: &str, keys: &str) -> (Windows, reovim_client_tui::Tui) {
    scrolled_in(name, &long_text().replace("line", "  line"), keys)
}

fn scrolled_in(
    name: &str,
    text: &str,
    keys: &str,
) -> (Windows, reovim_client_tui::Tui) {
    let (it, mut tui) = Windows::with_tui(name);
    it.rig.file("long", text.as_bytes());
    for part in std::iter::once(":set noscrollbar<CR>:edit long<CR>")
        .chain(keys.split_whitespace())
    {
        tui.frame(80, 23).unwrap();
        if part == "wheel" {
            tui.pointer(packet(1, 2, 3, 3)).unwrap();
            tui.tick().unwrap();
        } else {
            common::completed(&it.host, &mut tui, part);
        }
    }
    (it, tui)
}

/// The numbers of the lines `keys` left in capitals.
fn raised(name: &str, keys: &str) -> Vec<usize> {
    let (it, mut tui) = scrolled(name, keys);
    // Each scroll in a run waits until its cursor is painted.
    for _ in 0..8 {
        tui.frame(80, 23).unwrap();
        tui.tick().unwrap();
    }
    common::completed(&it.host, &mut tui, "ggyG");
    let text = common::cat(&it.host, "registers/\"");
    (1..)
        .zip(text.lines())
        .filter(|(_, line)| line.contains('L'))
        .map(|(number, _)| number)
        .collect()
}

/// The lines are nvim v0.13.0's in a window as high.
#[test]
fn a_selection_a_scroll_moved_is_repeated_by_size() {
    let table = [
        ("40G0 v<C-d> ~1G .", [1..=11, 40..=50]),
        // `21v`: the size as many times, to the last line.
        ("40G0 v<C-d> ~1G 2.", [1..=39, 51..=99]),
        ("40G0 V<C-u> ~60G .", [29..=40, 60..=71]),
        ("40Gzt0 v<C-f> ~10G0 .", [10..=29, 40..=59]),
        ("40Gzb0 v<C-b> ~80G0 .", [22..=39, 80..=97]),
        ("40Gzt0 v<C-e> ~60G0 .", [40..=40, 60..=60]),
        ("40Gzb0 v<C-y> ~60G0 .", [39..=39, 60..=60]),
        ("40Gzt0 V<C-e> ~60G .", [40..=41, 60..=61]),
        ("gg0 v<C-d> j~60G0 .", [1..=12, 60..=71]),
        // Refused, so its keys are typed again, and scroll.
        ("G0 V<C-d> ~10G0 .", [10..=21, 100..=100]),
        ("40Gzt0 V wheel ~60G .", [40..=43, 60..=63]),
        // The first scroll moved the cursor, the last one did not.
        ("40Gzt0 V<C-e> jjjjj wheel ~60G .", [40..=46, 60..=66]),
        ("40Gzt0 V wheel jjjjj<C-e> ~60G .", [40..=48, 60..=68]),
        // After `$` it stood still too: 1 to 50, and 1 to 3 again.
        ("50Gzz0 V$<C-e> gg~3G0 .", [4..=20, 21..=50]),
        ("50Gzz0 V$ wheel gg~3G0 .", [4..=20, 21..=50]),
        ("40Gzt0 V$<C-e> ~60G0 .", [40..=41, 60..=61]),
        // The cursor stood still, so `52G` finds its line again.
        ("50Gzz0 V52G wheel ~60G .", [50..=51, 53..=60]),
        // This one's keys find its line again.
        ("40Gzt0 v45zt ~60G0 .", [40..=44, 45..=59]),
    ];
    for (keys, lines) in table {
        let lines: Vec<_> = lines.into_iter().flatten().collect();
        assert_eq!(raised("scroll-repeat", keys), lines, "{keys}");
    }
    // The `.` leaves nothing in front of the next change.
    let lines: Vec<_> = (11..=21).chain([80, 100]).collect();
    assert_eq!(raised("scroll-repeat", "G0 V<C-d> ~10G0 .V~80G ."), lines);
}

/// The keys before a scroll, in the same frame, moved the cursor or
/// the top it starts from. As above the lines are nvim's.
#[test]
fn a_scroll_in_a_macro_starts_from_the_cursor_of_that_moment() {
    for (keys, lines) in [
        ("40Gzt qaVj <C-e> ~q 70Gzz@a", vec![40, 41, 70, 71]),
        ("40Gzt qaj <C-e> V~q 70Gzz@a", vec![41, 71]),
        ("40Gzt qa5j <C-y> V~q 70Gzz@a", vec![45, 75]),
        ("40Gzt qaj zt <C-e> V~q 70Gzz@a", vec![42, 72]),
        ("40Gzt qa 3<C-e> j <C-y> V~q 70Gzt2@a", vec![44, 74, 76]),
        ("40Gzt qav$ <C-e> ~q 70Gzz@a", vec![40, 41, 70]),
        // The `~` went to the line above the top, which is shown then.
        ("40Gzt qaVj <C-e> ~q 70Gzt2@a", vec![40, 41]),
        ("40Gzt Vj <C-e> ~70Gzt0 .", vec![40, 41, 70, 71]),
        // The last frame shows the same top and an older cursor.
        ("40Gzt qaVj <C-e> ~q 70Gzz @a", vec![40, 41, 70, 71]),
        ("40Gzt qa5j <C-y> V~q 70Gzz @a", vec![45, 75]),
    ] {
        assert_eq!(raised("scroll-moment", keys), lines, "{keys}");
    }
}

/// As nvim, `p` and `P` put as in Normal mode, and `d` goes by size.
#[test]
fn a_put_over_a_scrolled_selection_is_repeated_as_a_put() {
    let text = "a\nb\nc\nd\ne\nf\ng\nh\n".to_owned() + &"x\n".repeat(40);
    for (keys, first) in [
        ("yyjzt V<C-e> \"0pG5G0 .", "a\na\nd\ne\nf\na\ng\nh\n"),
        ("yyjzt V wheel \"0pG3G0 .", "a\na\nf\na\ng\nh\n"),
        ("yyjzt V<C-e> pG5G0 .", "a\na\nd\ne\nf\nb\nc\ng\nh\n"),
        ("yyjzt V<C-e> PG5G0 .", "a\na\nd\ne\na\nf\ng\nh\n"),
        ("yyjzt V<C-e> \"_dG4G0 .", "a\nd\ne\nh\n"),
    ] {
        let (it, _tui) = scrolled_in("scroll-put", &text, keys);
        let left = first.to_owned() + &"x\n".repeat(40);
        assert_eq!(it.editor.text(), left, "{keys}");
    }
}

/// A search line that is left puts back what the wheel moved.
#[test]
fn the_wheel_under_a_search_line_selects_nothing() {
    let text = "abc ab\ncd ab e\nabc\nx ab\n";
    let keys = "vw/ab wheel <Esc> dj0 .";
    let (it, _tui) = scrolled_in("scroll-prompt", text, keys);
    assert_eq!(it.editor.text(), "b\nb e\nabc\nx ab\n");
}

/// A scroll that leaves the cursor is no refused key: a macro runs on.
#[test]
fn a_scroll_under_a_still_cursor_does_not_stop_a_macro() {
    let (it, mut tui) = scrolled("scroll-macro", "5G qa <C-e> xq @a");
    common::completed(&it.host, &mut tui, "yy");
    assert_eq!(common::cat(&it.host, "registers/\""), "  ne-004\n");
}

/// The column a motion after a scroll reaches is the one kept.
#[test]
fn a_motion_after_a_scroll_sets_the_wanted_column() {
    let (it, _tui) = scrolled("scroll-want", "40Gzt0 v<C-e> l j");
    assert_eq!(it.editor.position(), (41, 1));
}

/// A scroll or the wheel leaves the wanted column, as in nvim: on
/// another line, and for the next `j`, the cursor goes back to it.
#[test]
fn a_scroll_keeps_the_wanted_column() {
    let text = "ab\nabcd\nabcdef\na\n".repeat(25);
    for (keys, line, at) in [
        ("41Gzt$ <C-e>", 42, 3),
        ("41Gzt$ <C-e> j", 43, 5),
        ("41Gzt$ <C-d> j", 53, 1),
        ("43Gzt5l 2<C-e>", 45, 1),
        ("43Gzt5l 2<C-e> 2j", 47, 5),
        ("41Gzz$ zt j", 42, 3),
        ("41Gzz$ <C-e> j", 42, 3),
        ("41Gzt$ wheel", 44, 0),
        ("41Gzt$ wheel k", 43, 5),
        // The line break after `$`, and not in Normal mode.
        ("41Gztv$ <C-e>", 42, 4),
        ("41Gztv$ wheel k", 43, 6),
    ] {
        let (it, _tui) = scrolled_in("scroll-column", &text, keys);
        assert_eq!(it.editor.position(), (line - 1, at), "{keys}");
    }
}

/// A long line may start above the top: the cursor goes to its part
/// in sight, not back to the wanted column.
#[test]
fn a_scroll_into_a_wrapped_line_leaves_the_cursor_in_sight() {
    let text = format!("abcdef\n{}\n", "word ".repeat(60)) + &"x\n".repeat(40);
    for keys in ["3l 3<C-e>", "3l wheel"] {
        let keys = format!(":set<Space>wrap<CR> {keys}");
        let (it, _tui) = scrolled_in("scroll-wrapped", &text, &keys);
        assert_eq!(it.editor.position(), (1, 161), "{keys}");
    }
}

/// As Neovim: with too few rows `gj` and `gk` go as far as they can, and
/// the operator or the macro they are part of ends there.
#[test]
fn too_few_screen_rows_end_an_operator_and_a_macro() {
    let (it, mut tui) = Windows::with_tui("short-screen-rows");
    let text = format!("{}\nab\n", "x".repeat(120));
    it.rig.file("long", text.as_bytes());
    let keys = ":edit long<CR>:set wrap noscrollbar<CR>";
    common::completed(&it.host, &mut tui, keys);
    tui.frame(80, 23).unwrap();
    for (keys, place) in [
        ("gg0d3gj", (1, 0)),
        ("gg0qa3gjlq", (1, 1)),
        ("gg0@a", (1, 0)),
        ("gg02gj", (1, 0)),
        ("G0d3gk", (0, 0)),
        ("G0y2gk", (0, 0)),
        ("gg0G$", (1, 1)),
        ("gg0d2gj", (0, 0)),
        ("gg0G$", (0, 1)),
    ] {
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.editor.position(), place, "{keys}");
    }
}

/// A count of rows above the window's is no end of the text.
#[test]
fn a_count_of_screen_rows_goes_past_the_window() {
    let (it, mut tui) = Windows::with_tui("many-screen-rows");
    let text = "line\n".repeat(300);
    it.rig.file("many", text.as_bytes());
    let keys = ":edit many<CR>:set wrap noscrollbar<CR>";
    common::completed(&it.host, &mut tui, keys);
    tui.frame(80, 23).unwrap();
    for (keys, line) in [
        ("gg030gj", 30),
        ("60gj", 90),
        ("G030gk", 269),
        ("gg0qa30gjlq2@a", 90),
        ("gg0d30gjG", 269),
    ] {
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.editor.position().0, line, "{keys}");
    }
}

/// As Neovim: `o` copies an indent that goes when nothing follows it.
#[test]
fn a_click_out_of_a_fresh_line_takes_its_indent() {
    let (it, mut tui) = Windows::with_tui("click-fresh-indent");
    it.rig.file("indented", b"  ab\n  cd\n");
    common::completed(&it.host, &mut tui, ":edit indented<CR>o");
    assert_eq!(it.editor.position(), (1, 2));
    tui.frame(80, 23).unwrap();
    tui.pointer(packet(0, 3, 1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(it.editor.position().0, 0);
    common::completed(&it.host, &mut tui, "<Esc>j$");
    assert_eq!(it.editor.position(), (1, 0));
    common::completed(&it.host, &mut tui, "u");
    assert_eq!(it.editor.position().0, 0);
    common::completed(&it.host, &mut tui, "G$");
    assert_eq!(it.editor.position(), (1, 3));
}

/// The rest of a control character that the edge cuts has no place for the
/// cursor, which is drawn on the start: the row above the new top.
#[test]
fn scrolling_leaves_a_control_character_that_the_edge_cuts() {
    let (it, mut tui) = Windows::with_tui("scroll-cut-control");
    let long = format!("{}\x1b{}\n", "a".repeat(78), "b".repeat(300));
    it.rig.file("cut", format!("{long}{}", "x\n".repeat(40)).as_bytes());
    common::completed(&it.host, &mut tui, ":edit cut<CR>");
    common::completed(&it.host, &mut tui, ":set wrap showbreak=<CR>");
    for margin in [0, 2] {
        let set = format!(":set scrolloff={margin}<CR>gg0gj");
        common::completed(&it.host, &mut tui, &set);
        tui.frame(80, 24).unwrap();
        assert_eq!(it.view(it.first).cursor, 78);
        for top in [78, 157, 236, 315] {
            common::completed(&it.host, &mut tui, "<C-e>");
            tui.frame(80, 24).unwrap();
            let view = it.view(it.first);
            assert_eq!(view.top, top, "scrolloff={margin}");
            assert!(view.cursor > top, "{} {top}", view.cursor);
        }
    }
}

/// The same character at the bottom: its rest and then its start leave the
/// window, and the cursor goes to what is above.
#[test]
fn scrolling_up_leaves_a_cut_control_character_at_the_bottom() {
    let (it, mut tui) = Windows::with_tui("scroll-cut-control-up");
    let long = format!("{}\x1b{}\n", "a".repeat(78), "b".repeat(300));
    let before = "x\n".repeat(40);
    it.rig.file("cut", format!("{before}{long}").as_bytes());
    common::completed(&it.host, &mut tui, ":edit cut<CR>");
    common::completed(&it.host, &mut tui, ":set wrap showbreak=<CR>");
    for margin in [0, 2] {
        let set = format!(":set scrolloff={margin}<CR>G0gjzb");
        common::completed(&it.host, &mut tui, &set);
        tui.frame(80, 24).unwrap();
        let start = it.view(it.first);
        assert_eq!(start.cursor, 80 + 78);
        for rows in 1..=5 {
            common::completed(&it.host, &mut tui, "<C-y>");
            tui.frame(80, 24).unwrap();
            let view = it.view(it.first);
            // Each row above is a line of two bytes.
            assert_eq!(view.top, start.top - 2 * rows, "scrolloff={margin}");
        }
        assert!(it.view(it.first).cursor < start.cursor);
    }
}
