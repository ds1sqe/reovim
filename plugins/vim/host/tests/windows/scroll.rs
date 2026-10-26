//! Scroll policy and commands through the public Client resources.

use super::{ROOT, Windows, cell, common, ops};
use reovim_client_api::windows::pointer_rows;
use reovim_kernel_interface::{Calls, Error, Rights};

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
    let wrapped = pointer_rows::Hit { stamp: metrics.stamp, row: 1, col: 1 };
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
    assert!(tui.frame(80, 23).unwrap().status.contains("noscrollbar"));
    common::completed(&it.host, &mut tui, ":set scrollbar&<CR>");
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"1\n");
    common::completed(&it.host, &mut tui, ":set scrollbar?<CR>");
    assert!(tui.frame(80, 23).unwrap().status.contains("  scrollbar"));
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
