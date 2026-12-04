//! Horizontal motion and pointer hits use the painted text cells.

use super::{Tui, scene, typed};
use reovim_client_api::{NONE, width, windows::pointer};
use reovim_client_tui::Frame;

fn under(frame: &Frame) -> char {
    let (row, col) = frame.cursor;
    let mut cells = 0;
    frame.lines[usize::from(row)]
        .chars()
        .find(|&c| {
            cells += width(c);
            cells > usize::from(col)
        })
        .expect("cursor on a source glyph")
}

#[test]
fn each_motion_exposes_the_actual_cursor_glyph_and_context() {
    let line = format!("S\t界🙂{} WXYZ", "a".repeat(40));
    let source = format!("{line}\n{line}\nshort\n");
    let (_rig, _, _, mut tui) =
        super::scene_with("overflow-motion", source.as_bytes(), |r| {
            r.searching(None)
        });
    let first = tui.frame(24, 7).unwrap();
    assert!(first.lines[0].ends_with('›') && first.lines[1].ends_with('›'));
    assert_eq!(first.lines[2], "short");
    for (keys, expected) in [
        ("$", 'Z'),
        ("ma0", 'S'),
        ("0faw", 'W'),
        ("0/WXYZ<CR>", 'W'),
        ("0`a", 'Z'),
        ("0", 'S'),
    ] {
        typed(&mut tui, keys);
        let f = tui.frame(24, 7).unwrap();
        assert_eq!(under(&f), expected, "{keys}: {:?}", f.lines);
    }
    typed(&mut tui, "30l");
    let f = tui.frame(24, 7).unwrap();
    assert_eq!(under(&f), 'a');
    assert!(f.cursor.1 <= 14, "eight text cells before the right mark");
    for row in &f.lines[..2] {
        assert!(row.starts_with('‹') && row.ends_with('›'), "{row}");
    }
    typed(&mut tui, ":set wrap<CR>");
    let f = tui.frame(24, 7).unwrap();
    assert!(f.lines.iter().all(|row| !row.contains(['‹', '›'])));
    assert!(f.lines[0].starts_with('S'));
}

#[test]
fn sidescrolloff_zero_and_counted_horizontal_commands() {
    let source = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ\n";
    let (_rig, _, editor, mut tui) = scene("overflow-keys", source);
    typed(&mut tui, ":set siso=0<CR>");
    tui.frame(10, 5).unwrap();
    for (keys, position, row) in [
        ("3zl", 4, "‹456789AB›"),
        ("2zh", 4, "‹23456789›"),
        ("12l", 16, "‹9ABCDEFG›"),
        ("2zs", 16, "‹GHIJKLMN›"),
        ("3ze", 16, "‹9ABCDEFG›"),
        ("$", 35, "‹RSTUVWXYZ"),
        ("zs", 35, "‹Z"),
    ] {
        typed(&mut tui, keys);
        let f = tui.frame(10, 5).unwrap();
        assert_eq!(editor.position(), (0, position), "{keys}");
        assert_eq!(f.lines[0], row, "{keys}");
        assert_eq!(under(&f), char::from(source[position]));
    }
}

fn point(tui: &mut Tui, action: u8, col: i64, dx: i64) {
    tui.pointer(pointer::Event {
        seq: 0,
        when: 0,
        source: NONE,
        window: NONE,
        mapping: 0,
        row: 0,
        col,
        action,
        button: u8::from(action == 1),
        modifiers: 0,
        dy: 0,
        dx,
        host_momentum: false,
    })
    .unwrap();
    tui.tick().unwrap();
}

#[test]
fn wheel_moves_cells_and_clicks_use_the_shifted_projection() {
    let (_rig, _, editor, mut tui) =
        scene("overflow-wheel", b"0123456789abcdefghijk\n");
    typed(&mut tui, ":set siso=0<CR>");
    tui.frame(10, 5).unwrap();
    point(&mut tui, 3, 2, 4);
    let f = tui.frame(10, 5).unwrap();
    assert_eq!(f.lines[0], "‹56789abc›");
    assert_eq!(under(&f), '5');
    point(&mut tui, 1, 4, 0);
    assert_eq!(editor.position(), (0, 8));
    tui.frame(10, 5).unwrap();
    point(&mut tui, 3, 2, -4);
    assert_eq!(tui.frame(10, 5).unwrap().lines[0], "012345678›");
}

#[test]
fn wide_scalars_are_whole_at_both_edges_and_marks_are_dim() {
    let source = "a界bc🙂defgh\n";
    let (_rig, _, _, mut tui) = scene("overflow-wide", source.as_bytes());
    typed(&mut tui, ":set siso=0<CR>");
    let f = tui.frame(7, 5).unwrap();
    assert_eq!(f.lines[0], "a界bc ›");
    assert!(
        f.runs[0].iter().any(|r| r.style == reovim_sdk::look::DIM
            && r.from == "a界bc ".len() as u64)
    );
    typed(&mut tui, "4l");
    tui.frame(7, 5).unwrap();
    typed(&mut tui, "ze");
    let f = tui.frame(7, 5).unwrap();
    assert_eq!(f.lines[0], "‹ bc🙂›");
    assert_eq!(under(&f), '🙂');
}

#[test]
fn a_tiny_window_keeps_the_cursor_and_never_splits_its_wide_glyph() {
    let (_rig, _, _, mut tui) = scene("overflow-tiny", "a界z\n".as_bytes());
    let first = tui.frame(1, 5).unwrap();
    assert_eq!(first.lines[0], "a");
    typed(&mut tui, "l");
    let wide = tui.frame(2, 5).unwrap();
    assert_eq!(wide.lines[0], "界");
    assert_eq!(wide.cursor, (0, 0));
    typed(&mut tui, "$");
    let last = tui.frame(1, 5).unwrap();
    assert_eq!(last.lines[0], "z");
    assert_eq!(last.cursor, (0, 0));
}

#[test]
fn sideways_projection_tracks_both_cursor_shapes_on_an_expanded_tab() {
    let (_rig, _, _, mut tui) = scene("overflow-tab", b"ABCDEFGH\tXYZ\n");
    typed(&mut tui, ":set siso=0 list listchars=tab:>-<CR>8l");
    let block = tui.frame(8, 5).unwrap();
    assert_eq!(under(&block), '-');
    assert_eq!(block.cursor, (0, 6));
    typed(&mut tui, "i");
    let bar = tui.frame(8, 5).unwrap();
    assert_eq!(under(&bar), '>');
    assert_eq!(bar.cursor, (0, 1));
}
