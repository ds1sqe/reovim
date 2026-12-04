//! Virtual projection through the editing owner and declared layout.

use super::{Tui, frame, scene, typed};
use reovim_client::Host;
use reovim_client_api::{
    NONE,
    looks::Virtual,
    windows::{pointer, pointer_rows},
};
use reovim_kernel_interface::{Calls, Rights};
use std::fmt::Write as _;

fn item(at: u64, placement: u8, text: &str) -> Virtual {
    Virtual {
        column: 0,
        until: 0,
        at,
        placement,
        priority: 0,
        text: text.into(),
        style: reovim_sdk::sgr::GREEN,
    }
}

fn decorations() -> Vec<Virtual> {
    vec![
        item(0, Virtual::ABOVE, "above"),
        item(6, Virtual::COL, "<hint>"),
        item(0, Virtual::EOL, "diagnostic"),
        item(0, Virtual::BELOW, "below"),
    ]
}

fn click(tui: &mut Tui, row: i64, col: i64) {
    tui.frame(80, 24).unwrap();
    tui.pointer(pointer::Event {
        seq: 0,
        when: 0,
        source: NONE,
        window: NONE,
        mapping: 0,
        row,
        col,
        action: 1,
        button: 1,
        modifiers: 0,
        dy: 0,
        dx: 0,
        host_momentum: false,
    })
    .unwrap();
    tui.tick().unwrap();
}

#[test]
fn pointer_distinguishes_inline_anchors_from_virtual_rows_and_eol() {
    let source = b"alpha beta\nsecond\n";
    let (rig, host, editor, mut tui) = scene("virtual-pointer", source);
    reovim_rig::looks::virtuals(&host, "virtuals", decorations()).unwrap();
    tui.tick().unwrap();
    let shown = frame(&mut tui);
    assert_eq!(
        shown.lines[..4],
        ["above", "alpha <hint>beta diagnostic", "below", "second"]
    );
    click(&mut tui, 1, 8);
    assert_eq!(editor.position(), (0, 6));
    assert_eq!(frame(&mut tui).cursor, (1, 12));
    click(&mut tui, 1, 2);
    assert_eq!(editor.position(), (0, 2));
    click(&mut tui, 1, 14);
    assert_eq!(editor.position(), (0, 8));
    for (row, col) in [(1, 19), (0, 0), (2, 0)] {
        click(&mut tui, row, col);
        assert_eq!(editor.position(), (0, 8));
    }
    typed(&mut tui, ":set nu scl=yes<CR>");
    assert_eq!(frame(&mut tui).lines[0], "     above");
    click(&mut tui, 0, 0);
    assert_eq!(editor.position(), (0, 8));
    typed(&mut tui, ":w<CR>");
    assert_eq!(rig.disk("one"), source);
    assert_eq!(editor.text(), String::from_utf8(source.to_vec()).unwrap());
}

#[test]
fn screen_motion_and_half_page_count_virtual_height_without_entering_rows() {
    let mut source = String::from("alpha beta\nsecond\n");
    for i in 3..=100 {
        writeln!(source, "line {i}").unwrap();
    }
    let (_rig, host, editor, mut tui) =
        scene("virtual-motion", source.as_bytes());
    reovim_rig::looks::virtuals(&host, "virtuals", decorations()).unwrap();
    tui.tick().unwrap();
    frame(&mut tui);
    typed(&mut tui, "gj");
    assert_eq!(editor.position(), (1, 0));
    assert_eq!(frame(&mut tui).cursor, (3, 0));
    typed(&mut tui, "gk");
    assert_eq!(editor.position(), (0, 0));
    assert_eq!(frame(&mut tui).cursor, (1, 0));
    typed(&mut tui, "<C-d>");
    assert_eq!(editor.position(), (10, 0));
    assert_eq!(frame(&mut tui).lines[0], "line 11");
    typed(&mut tui, "<C-u>");
    assert_eq!(editor.position(), (0, 0));
    assert_eq!(editor.text(), source);
    host.unload("virtuals").unwrap();
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).cursor, (0, 0));
}

#[test]
fn every_placement_keeps_unicode_tabs_and_wrap_geometry() {
    for (placement, expected, cursor) in [
        (Virtual::COL, vec!["한   ", "↪   ", "↪界ab", "cd"], (2, 3)),
        (Virtual::EOL, vec!["ab 한", "cd"], (0, 0)),
        (Virtual::ABOVE, vec!["한  ›", "ab", "cd"], (1, 0)),
        (Virtual::BELOW, vec!["ab", "한  ›", "cd"], (0, 0)),
    ] {
        let (_rig, host, editor, mut tui) =
            scene(&format!("virtual-wrap-{placement}"), b"ab\ncd\n");
        reovim_rig::looks::virtuals(
            &host,
            "virtuals",
            vec![item(0, placement, "한\t界")],
        )
        .unwrap();
        typed(&mut tui, ":set wrap<CR>");
        let shown = tui.frame(5, 8).unwrap();
        assert_eq!(shown.lines[..expected.len()], expected);
        assert_eq!(shown.cursor, cursor);
        assert_eq!(editor.position(), (0, 0));
        assert_eq!(editor.text(), "ab\ncd\n");
    }
}

fn mapping<T>(
    host: &Host,
    run: impl FnOnce(pointer_rows::Call<'_, &dyn Calls>) -> T,
) -> T {
    use reovim_sdk::{cell, ops, walk::ROOT};
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows/0/layout").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let result =
        run(reovim_client_api::windows::pointer_rows::Call(&mut caller, h));
    ops::close(&ctx, h).unwrap();
    result
}

#[test]
fn above_rows_obey_scrolloff_shrink_the_thumb_and_fence_old_hits() {
    use reovim_client_api::windows::pointer_rows;
    use reovim_kernel_interface::Error;
    let mut text = String::new();
    for i in 1..=10 {
        writeln!(text, "line {i}").unwrap();
    }
    let (_rig, host, editor, mut tui) =
        scene("virtual-scrolloff", text.as_bytes());
    typed(&mut tui, ":set scrollbar so=3<CR>");
    let plain = tui.frame(80, 8).unwrap();
    assert!(plain.lines[3].ends_with('┃'));
    let before = mapping(&host, |mut call| call.metrics()).unwrap();
    let items =
        (0..5).map(|i| item(0, Virtual::ABOVE, &format!("A{i}"))).collect();
    reovim_rig::looks::virtuals(&host, "virtuals", items).unwrap();
    tui.tick().unwrap();
    let shown = tui.frame(80, 8).unwrap();
    assert!(shown.lines[0].starts_with("A2"));
    assert!(shown.lines[3].starts_with("line 1"));
    assert!(shown.lines[3].ends_with('│'));
    assert_eq!(shown.cursor, (3, 0));
    assert_eq!(editor.position(), (0, 0));
    let after = mapping(&host, |mut call| call.metrics()).unwrap();
    assert_eq!((after.top, after.visible, after.total), (0, 4, 10));
    assert_eq!(before.stamp.head, after.stamp.head);
    assert!(after.stamp.mapping > before.stamp.mapping);
    let old = pointer_rows::Hit { stamp: before.stamp, row: 0, col: 1 };
    assert_eq!(mapping(&host, |mut call| call.hit(old)), Err(Error::Stale));
}

#[test]
fn inline_cells_keep_colorcolumn_on_source_columns() {
    let (_rig, host, _editor, mut tui) = scene("virtual-colorcolumn", b"ab\n");
    reovim_rig::looks::virtuals(
        &host,
        "virtuals",
        vec![item(1, Virtual::COL, "<hint>")],
    )
    .unwrap();
    typed(&mut tui, ":set cc=2,8<CR>");
    let shown = tui.frame(20, 8).unwrap();
    let style = reovim_sdk::sgr::look(reovim_sdk::sgr::COLORCOLUMN);
    assert!(shown.lines[0].starts_with("a<hint>b"));
    assert!(
        shown.runs[0]
            .iter()
            .any(|r| r.from == 7 && r.to == 8 && r.style == style)
    );
    assert!(
        shown.runs[0]
            .iter()
            .any(|r| r.from == 13 && r.to == 14 && r.style == style)
    );
}

#[test]
fn overflow_marks_surround_shifted_inline_overlay_and_eol_cells() {
    let first = "0123456789 ABCDEFGH";
    let source = format!("{first}\nabcd\n");
    let (_rig, host, _, mut tui) = scene("overflow-virtual", source.as_bytes());
    let mut overlay = item(0, Virtual::OVERLAY, "!");
    overlay.column = 10;
    let items = vec![
        overlay,
        item(11, Virtual::COL, "[i]"),
        item(first.len() as u64 + 1, Virtual::EOL, "note"),
    ];
    reovim_rig::looks::virtuals(&host, "virtuals", items).unwrap();
    typed(&mut tui, ":set siso=0<CR>");
    assert_eq!(tui.frame(10, 6).unwrap().lines[1], "abcd note");
    typed(&mut tui, "5zl");
    let f = tui.frame(10, 6).unwrap();
    assert_eq!(f.lines[0], "‹6789![i]›");
    assert_eq!(f.lines[1], "‹ote");
}

#[test]
fn whole_virtual_rows_mark_only_overflow_and_keep_their_start() {
    let (_, host, _, mut tui) = scene("virtual-overflow", b"0123456789ABC\n");
    let items = vec![
        item(0, Virtual::ABOVE, "abcdefghijk"),
        item(0, Virtual::BELOW, "12345678"),
    ];
    reovim_rig::looks::virtuals(&host, "virtuals", items).unwrap();
    tui.tick().unwrap();
    typed(&mut tui, "$");
    let shown = tui.frame(8, 8).unwrap();
    assert_eq!(shown.lines[0], "abcdefg›");
    assert_eq!(shown.lines[2], "12345678");
}
