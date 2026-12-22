//! Selection edges travel with the meaning, independent of the theme.
use reovim_sdk::{look, sgr};

#[test]
fn a_selection_round_trips_the_cells_left_plain_at_either_end() {
    assert_eq!(sgr::clipped_selection(0, 0), sgr::SELECTION);
    for (left, right) in [(0, 0), (0, 3), (1, 4), (255, 0), (0, 255)] {
        let style = sgr::clipped_selection(left, right);
        assert_eq!(sgr::selection_edges(style), Some((left, right)));
        if style != sgr::SELECTION {
            assert!(!look::valid(style));
        }
    }
    assert_eq!(sgr::selection_edges(sgr::MATCH), None);
    assert_eq!(sgr::selection_edges(sgr::MARKER), None);
    assert_eq!(sgr::selection_edges(u64::MAX), None);
}

#[test]
fn a_drawer_without_edge_support_still_draws_the_selection() {
    let style = sgr::clipped_selection(1, 4);
    let expected = sgr::look(sgr::SELECTION);
    assert_ne!(expected, 0);
    assert_eq!(sgr::look(style), expected);
    let theme = sgr::Theme::new(&[("selection", look::BOLD)], &[]).unwrap();
    assert_eq!(theme.look(style), look::BOLD);
}
