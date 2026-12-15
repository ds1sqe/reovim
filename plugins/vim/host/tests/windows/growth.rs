//! Focus through the manager, Vim and the rendered file area.
use super::{Windows, common, read_current, size};
use reovim_sdk::sgr;

#[test]
fn moving_either_way_grows_the_tile_until_disabled() {
    let (it, mut tui) = Windows::with_tui("grow-focus");
    tui.frame(200, 40).unwrap();
    common::completed(&it.host, &mut tui, ":vs<CR>");
    let left = it.api(read_current).unwrap().window;
    for (keys, window) in [("", left), ("<C-l>", it.first), ("<C-h>", left)] {
        common::completed(&it.host, &mut tui, keys);
        tui.frame(200, 40).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, window);
        assert_eq!(size(&it, window).cols, 124);
    }
    common::completed(&it.host, &mut tui, ":set noautoresize<CR><C-l>");
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, left).cols, 124);
    assert_eq!(size(&it, it.first).cols, 75);
    common::completed(&it.host, &mut tui, "<Space>ta");
    assert_eq!(it.editor.message(), "autoresize: on");
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, it.first).cols, 124);
    common::completed(&it.host, &mut tui, "<Space>ta");
    assert_eq!(it.editor.message(), "autoresize: off");
    assert_eq!(common::cat(&it.host, "options/autoresize"), "0\n");
}

#[test]
fn the_nearest_tile_gives_first_and_the_outer_keeps_its_minimum() {
    let (it, mut tui) = Windows::with_tui("grow-nearest");
    tui.frame(300, 40).unwrap();
    let middle = it.split();
    let right = it.split();
    tui.frame(300, 40).unwrap();
    assert_eq!(size(&it, right).cols, 186);
    assert_eq!(size(&it, middle).cols, 40);
    assert_eq!(size(&it, it.first).cols, 72);
    it.focus(it.first);
    tui.frame(300, 40).unwrap();
    assert_eq!(size(&it, it.first).cols, 186);
    assert!(size(&it, middle).cols >= 40);
    assert!(size(&it, right).cols >= 40);
}

#[test]
fn axes_fit_independently_and_preserve_a_small_split() {
    let (it, mut tui) = Windows::with_tui("grow-axes");
    tui.frame(100, 51).unwrap();
    let right = it.split();
    common::completed(&it.host, &mut tui, ":split<CR>");
    let top = it.api(read_current).unwrap().window;
    tui.frame(100, 51).unwrap();
    assert_eq!(size(&it, top).cols, 50);
    assert_eq!(it.rows(top), 31);
    assert_eq!(it.rows(right), 18);
    it.focus(right);
    tui.frame(100, 51).unwrap();
    assert_eq!(it.rows(right), 31);
    assert_eq!(size(&it, right).cols, 50);
}

#[test]
fn counted_split_and_return_from_output_keep_a_manual_size() {
    let (it, mut tui) = Windows::with_tui("grow-counted");
    tui.frame(200, 40).unwrap();
    common::completed(&it.host, &mut tui, ":55vsplit<CR>");
    let left = it.api(read_current).unwrap().window;
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, left).cols, 55);
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let output = it.api(read_current).unwrap().window;
    assert_ne!(left, output);
    it.focus(left);
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, left).cols, 55);
    let before = size(&it, output);
    it.focus(it.first);
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, it.first).cols, 124);
    assert_eq!(size(&it, output), before);
}

#[test]
fn columns_follow_focus_independently_of_sizes() {
    let (it, mut tui) = Windows::with_tui("grow-columns");
    common::completed(&it.host, &mut tui, ":set scl=yes cc=2,8<CR>:vs<CR>");
    for (keys, left, right) in [
        ("", true, false),
        ("<C-l>", false, true),
        ("<Space>tf", true, true),
        ("<Space>tf", false, true),
    ] {
        common::completed(&it.host, &mut tui, keys);
        let frame = tui.frame(80, 23).unwrap();
        for (start, shown) in [(0, left), (41, right)] {
            check_colors(&frame, start, shown);
        }
    }
    assert_eq!(it.editor.message(), "focuscolumns: on");
}

#[test]
fn side_bottom_and_float_keep_their_cells_during_growth() {
    use super::super::{NONE, floats::placement, places::place};
    let (it, mut tui) = Windows::with_tui("grow-tools");
    tui.frame(240, 54).unwrap();
    let right = it.split();
    let float = it.split();
    it.api(|c| c.floating(placement(float, NONE, true))).unwrap();
    let side = place(&it, "side", 1).unwrap();
    let bottom = place(&it, "bottom", 2).unwrap();
    it.focus(it.first);
    tui.frame(240, 54).unwrap();
    assert_eq!(size(&it, it.first).cols, 124);
    assert_eq!(size(&it, side).cols, 40);
    assert_eq!(it.rows(bottom), 2);
    assert_eq!(size(&it, float).cols, 12);
    assert_eq!(it.rows(float), 4);
    let tools = [side, bottom, float];
    let before = tools.map(|rd| size(&it, rd));
    it.focus(right);
    tui.frame(240, 54).unwrap();
    assert_eq!(size(&it, right).cols, 124);
    assert_eq!(tools.map(|rd| size(&it, rd)), before);
    it.api(|c| c.equalize(NONE)).unwrap();
    tui.frame(240, 54).unwrap();
    let equal = size(&it, right);
    assert_ne!(equal.cols, 124);
    it.focus(float);
    it.focus(right);
    tui.frame(240, 54).unwrap();
    assert_eq!(size(&it, right), equal);
}

fn check_colors(frame: &reovim_client_tui::Frame, start: usize, shown: bool) {
    let text: String = frame.lines[0].chars().skip(start).take(6).collect();
    let expected = if shown { " alpha" } else { "alpha" };
    assert!(text.starts_with(expected), "{text:?}");
    let color = sgr::look(sgr::COLORCOLUMN);
    for col in [1, 7] {
        let at = start + col + usize::from(shown);
        let byte = frame.lines[0].char_indices().nth(at).unwrap().0;
        let byte = u64::try_from(byte).unwrap();
        let colored = frame.runs[0]
            .iter()
            .any(|r| r.style == color && r.from <= byte && byte < r.to);
        assert_eq!(colored, shown, "{at} {:?}", frame.runs[0]);
    }
}

#[test]
fn each_axis_stops_one_cell_short_of_its_minimum() {
    for (cols, rows, width, height) in
        [(106, 29, 53, 17), (107, 28, 66, 13), (109, 30, 68, 18)]
    {
        let (it, mut tui) = Windows::with_tui("grow-limits");
        tui.frame(cols, rows).unwrap();
        let right = it.split();
        common::completed(&it.host, &mut tui, ":split<CR>");
        it.focus(right);
        tui.frame(cols, rows).unwrap();
        assert_eq!(size(&it, right).cols, width, "{cols}");
        assert_eq!(it.rows(right), height, "{rows}");
    }
}

#[test]
fn close_fits_the_surviving_tree_and_enabling_respects_zoom() {
    use super::super::NONE;
    let (it, mut tui) = Windows::with_tui("grow-after-close");
    tui.frame(200, 40).unwrap();
    let middle = it.split();
    let right = it.split();
    it.api(|c| c.close(right)).unwrap();
    tui.frame(200, 40).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, middle);
    assert_eq!(size(&it, middle).cols, 124);
    it.api(|c| c.equalize(NONE)).unwrap();
    tui.frame(200, 40).unwrap();
    let equal = size(&it, middle);
    assert_ne!(equal.cols, 124);
    it.api(|c| c.zoom(middle)).unwrap();
    common::completed(&it.host, &mut tui, "<Space>ta<Space>ta");
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, middle).cols, 200);
    it.api(|c| c.zoom(middle)).unwrap();
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, middle), equal);
}

#[test]
fn an_unavailable_focus_layout_keeps_the_move_and_existing_sizes() {
    use super::super::{geometry, tabs};
    use reovim_sdk::{decode, ops};
    let it = Windows::new("grow-unavailable");
    it.split();
    let before = it.api(read_current).unwrap();
    let tab: tabs::Tab =
        decode(&ops::bytes(&it.host.own(), before.tab).unwrap()).unwrap();
    let root = it.api(|c| c.node(tab.root)).unwrap();
    it.fitting.pages.replace(vec![geometry::Weights {
        items: vec![geometry::Weight { node: tab.root, share: 1, total: 79 }],
        next: tab.root,
    }]);
    it.fitting.fail.set(true);
    it.focus(it.first);
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    let after = it.api(|c| c.node(tab.root)).unwrap();
    assert_eq!((after.share, after.total), (root.share, root.total));
}

#[test]
fn entering_an_outer_tile_takes_room_from_the_middle_first() {
    let (it, mut tui) = Windows::with_tui("grow-neighbour");
    tui.frame(300, 42).unwrap();
    common::completed(&it.host, &mut tui, ":vs<CR>");
    let middle = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":vs<CR>");
    let left = it.api(read_current).unwrap().window;
    let widths = || [left, middle, it.first].map(|w| size(&it, w).cols);
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "160<C-w>|");
    it.focus(left);
    common::completed(&it.host, &mut tui, "70<C-w>|");
    tui.frame(300, 42).unwrap();
    assert_eq!(widths(), [70, 156, 72]);
    it.focus(it.first);
    tui.frame(300, 42).unwrap();
    assert_eq!(widths(), [70, 42, 186]);
}

#[test]
fn enabling_on_the_left_preserves_the_far_right_tile() {
    let (it, mut tui) = Windows::with_tui("grow-enable-left");
    tui.frame(300, 42).unwrap();
    common::completed(&it.host, &mut tui, ":set noautoresize<CR>");
    let middle = it.split();
    let right = it.split();
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "118<C-w>|");
    it.focus(right);
    common::completed(&it.host, &mut tui, "70<C-w>|");
    it.focus(it.first);
    let widths = || [it.first, middle, right].map(|w| size(&it, w).cols);
    tui.frame(300, 42).unwrap();
    assert_eq!(widths(), [118, 110, 70]);
    common::completed(&it.host, &mut tui, "<Space>ta");
    tui.frame(300, 42).unwrap();
    assert_eq!(widths(), [186, 42, 70]);
}

#[test]
fn split_uses_the_rows_available_after_enter() {
    let (it, mut tui) = Windows::with_tui("grow-split-prompt");
    tui.frame(106, 29).unwrap();
    common::completed(&it.host, &mut tui, ":vsplit<CR>");
    let left = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":split");
    tui.frame(106, 29).unwrap();
    assert_eq!(it.rows(left), 27);
    common::completed(&it.host, &mut tui, "<CR>");
    tui.frame(106, 29).unwrap();
    let top = it.api(read_current).unwrap().window;
    assert_eq!((it.rows(top), it.rows(left)), (17, 10));
}

#[test]
fn vsplit_refits_the_shared_height_after_enter() {
    let (it, mut tui) = Windows::with_tui("grow-vsplit-prompt");
    tui.frame(200, 29).unwrap();
    common::completed(&it.host, &mut tui, ":split<CR><C-w>=");
    let top = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":vsplit");
    tui.frame(200, 29).unwrap();
    assert_eq!(it.rows(top) + it.rows(it.first), 26);
    common::completed(&it.host, &mut tui, "<CR>");
    tui.frame(200, 29).unwrap();
    let left = it.api(read_current).unwrap().window;
    assert_eq!(size(&it, left).cols, 124);
    assert_eq!((it.rows(left), it.rows(it.first)), (17, 10));
}

#[test]
fn switching_back_to_a_tab_fits_its_manually_sized_tile() {
    let (it, mut tui) = Windows::with_tui("grow-tab");
    tui.frame(200, 40).unwrap();
    let right = it.split();
    common::completed(&it.host, &mut tui, "65<C-w>|");
    tui.frame(200, 40).unwrap();
    assert_eq!(size(&it, right).cols, 65);
    common::completed(&it.host, &mut tui, ":tabnew b<CR>");
    tui.frame(200, 40).unwrap();
    assert_ne!(it.api(read_current).unwrap().window, right);
    common::completed(&it.host, &mut tui, "gt");
    tui.frame(200, 40).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, right);
    assert_eq!(size(&it, right).cols, 124);
}
