//! Positions captured from nvim v0.12.6 in an 80x24 terminal UI.

use super::{place, windows};
use reovim_client_api::{NONE, window::Size};

#[test]
fn editor_anchors_match_captured_nvim_terminal_geometry() {
    let positions = [
        [(2, 3), (0, 0), (19, 68), (19, 68)],
        [(2, 0), (0, 0), (19, 67), (19, 68)],
        [(0, 3), (0, 0), (19, 68), (19, 68)],
        [(0, 0), (0, 0), (19, 67), (19, 68)],
    ];
    let offsets = [(2, 3), (-2, -3), (23, 79), (50, 100)];
    for (corner, expected) in positions.iter().enumerate() {
        check_corner(u8::try_from(corner).unwrap(), &offsets, expected);
    }
    for (width, height, row, col) in
        [(90, 30, 0, 0), (80, 23, 0, 0), (1, 1, 2, 3), (40, 12, 2, 3)]
    {
        let mut request = request();
        request.width = width;
        request.height = height;
        let area = place(&request, (0, 0), &Size { cols: 80, rows: 23 }, 0);
        assert_eq!((area.row, area.col), (row, col));
        assert_eq!((area.cols, area.rows), (width.min(80), height.min(23)));
    }
}

fn check_corner(corner: u8, offsets: &[(i64, i64)], expected: &[(u64, u64)]) {
    for ((row, col), expected) in offsets.iter().zip(expected) {
        let mut request = request();
        request.corner = corner;
        request.row = *row;
        request.col = *col;
        let area = place(&request, (0, 0), &Size { cols: 80, rows: 23 }, 0);
        assert_eq!((area.row, area.col), *expected);
        assert_eq!((area.cols, area.rows), (12, 4));
    }
}

#[test]
fn window_anchor_and_border_reflow_inside_resized_area() {
    let mut request = request();
    request.row = -1;
    request.col = 1;
    let area = place(&request, (5, 20), &Size { cols: 80, rows: 23 }, 1);
    assert_eq!((area.row, area.col, area.rows, area.cols), (5, 22, 4, 12));
    let small = place(&request, (5, 20), &Size { cols: 8, rows: 5 }, 1);
    assert_eq!((small.row, small.col, small.rows, small.cols), (1, 1, 3, 6));
    request.row = i64::MIN;
    request.col = i64::MAX;
    request.width = u64::MAX;
    let edge =
        place(&request, (u64::MAX, u64::MAX), &Size { cols: 8, rows: 5 }, 1);
    assert_eq!((edge.row, edge.col, edge.rows, edge.cols), (1, 1, 3, 6));
}

fn request() -> windows::Float {
    windows::Float {
        window: NONE,
        anchor: NONE,
        at: 0,
        corner: 0,
        row: 2,
        col: 3,
        width: 12,
        height: 4,
        z: 50,
        focusable: false,
        mouse: true,
    }
}

#[test]
fn bordered_and_cursor_anchors_match_the_extra_nvim_capture() {
    let bordered = [
        [(2, 3), (17, 66)],
        [(2, 0), (17, 65)],
        [(0, 3), (17, 66)],
        [(0, 0), (17, 65)],
    ];
    for (corner, positions) in bordered.iter().enumerate() {
        check_border_corner(u8::try_from(corner).unwrap(), positions);
    }
    for (corner, expected) in
        [(0, (3, 4)), (1, (3, 0)), (2, (0, 4)), (3, (0, 0))]
    {
        let mut request = request();
        request.corner = corner;
        let area = place(&request, (1, 1), &Size { cols: 80, rows: 23 }, 0);
        assert_eq!((area.row, area.col), expected);
    }
}

fn check_border_corner(corner: u8, expected: &[(u64, u64)]) {
    for ((row, col), expected) in [(2, 3), (23, 79)].iter().zip(expected) {
        let mut request = request();
        request.corner = corner;
        request.row = *row;
        request.col = *col;
        let area = place(&request, (0, 0), &Size { cols: 80, rows: 23 }, 1);
        assert_eq!((area.row - 1, area.col - 1), *expected);
        assert_eq!((area.cols, area.rows), (12, 4));
    }
}
