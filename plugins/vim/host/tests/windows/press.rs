//! A press belongs to the frame on which it landed.
use super::super::scroll::packet;
use super::{Tui, Windows, common, read_current, size};

fn scene(name: &str, grow: bool, options: &str) -> (Windows, Tui) {
    let (it, mut tui) = Windows::with_tui(name);
    let text = "outer {{{\nbody\nend }}}\nabcdefghijklmnopqrstu\n";
    it.rig.file("lines", text.repeat(25).as_bytes());
    tui.frame(106, 30).unwrap();
    common::completed(&it.host, &mut tui, ":edit lines<CR>");
    if !grow {
        common::completed(&it.host, &mut tui, ":set noautoresize<CR>");
    }
    common::completed(&it.host, &mut tui, options);
    (it, tui)
}

fn lower(name: &str, grow: bool, options: &str) -> (Windows, Tui, i64) {
    let (it, mut tui) = scene(name, grow, options);
    common::completed(&it.host, &mut tui, "12<C-w>s");
    let frame = tui.frame(106, 30).unwrap();
    let start = frame.lines.iter().position(|s| s.contains("outer")).unwrap();
    let lower = start + 13;
    assert!(frame.lines[lower].contains("outer"));
    assert_eq!(it.rows(it.api(read_current).unwrap().window), 12);
    (it, tui, i64::try_from(lower).unwrap())
}

fn focused(it: &Windows, tui: &mut Tui, grow: bool) {
    tui.tick().unwrap();
    tui.frame(106, 30).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.rows(it.first), if grow { 18 } else { 16 });
}

fn text_press(name: &str, modifiers: u8, actions: &[u8]) {
    for grow in [false, true] {
        let (it, mut tui, row) = lower(name, grow, "");
        for &action in actions {
            let mut event = packet(row + 3, 17, action, 0);
            event.modifiers = modifiers;
            event.button = u8::from(action != 2);
            event.col += 2 * i64::from(action == 0);
            tui.pointer(event).unwrap();
        }
        focused(&it, &mut tui, grow);
        assert_eq!(it.editor.position(), (3, 17));
    }
}

#[test]
fn click_in_the_lower_window() {
    text_press("click-lower", 0, &[1, 2]);
}

#[test]
fn modified_click_in_the_lower_window() {
    text_press("modified-lower", 2, &[1, 2]);
}

#[test]
fn double_click_before_the_next_frame() {
    text_press("double-lower", 0, &[1, 2, 1, 2]);
}

#[test]
fn drag_starts_at_the_press() {
    text_press("drag-lower", 0, &[1, 0]);
}

#[test]
fn gutter_click_lands_at_the_line_start() {
    for grow in [false, true] {
        let (it, mut tui, row) = lower("press-number", grow, ":set nu<CR>");
        tui.pointer(packet(row + 3, 1, 1, 0)).unwrap();
        focused(&it, &mut tui, grow);
        assert_eq!(it.editor.position(), (3, 0));
    }
}

#[test]
fn fold_click_closes_the_pointed_range() {
    for grow in [false, true] {
        let (it, mut tui, row) = lower("press-fold", grow, ":set fdc=1<CR>");
        tui.pointer(packet(row + 4, 0, 1, 0)).unwrap();
        focused(&it, &mut tui, grow);
        assert_eq!(it.editor.position(), (4, 0));
        let frame = tui.frame(106, 30).unwrap();
        assert!(frame.lines.iter().any(|s| s.starts_with("++--3 lines:")));
    }
}

#[test]
fn scrollbar_press_seeks_from_the_drawn_track() {
    for grow in [false, true] {
        let (it, mut tui, row) = lower("press-track", grow, "");
        tui.pointer(packet(row + 7, 105, 1, 0)).unwrap();
        focused(&it, &mut tui, grow);
        // A 3-row thumb on a 16-row track travels 6 of 13 cells.
        let top = usize::try_from(it.view(it.first).top).unwrap();
        assert_eq!(it.editor.text()[..top].lines().count(), 38);
    }
}

#[test]
fn middle_of_three_columns() {
    for grow in [false, true] {
        let (it, mut tui) = scene("press-three", grow, "");
        tui.frame(300, 40).unwrap();
        let middle = it.split();
        it.split();
        tui.frame(300, 40).unwrap();
        let width = size(&it, middle).cols;
        let x = size(&it, it.first).cols + 1 + 17;
        tui.pointer(packet(3, i64::try_from(x).unwrap(), 1, 0)).unwrap();
        tui.tick().unwrap();
        tui.frame(300, 40).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, middle);
        assert_eq!(size(&it, middle).cols, if grow { 186 } else { width });
        assert_eq!(it.editor.position(), (3, 17));
    }
}

#[test]
fn second_press_returns_before_the_next_frame() {
    for grow in [false, true] {
        let (it, mut tui, row) = lower("press-return", grow, "");
        let upper = it.api(read_current).unwrap().window;
        tui.pointer(packet(row, 0, 1, 0)).unwrap();
        tui.pointer(packet(row, 0, 2, 0)).unwrap();
        tui.pointer(packet(row - 10, 17, 1, 0)).unwrap();
        tui.tick().unwrap();
        tui.frame(106, 30).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, upper);
        assert_eq!(it.rows(upper), if grow { 18 } else { 12 });
        assert_eq!(it.editor.position(), (3, 17));
    }
}
