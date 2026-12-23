//! What a jump out of the window shows, as Neovim 0.13.0 does: no more
//! than it must when the line is near, else the line in the middle.
mod common;

use common::{on, typed};

/// `(keys, top)` in `height` rows over 100 lines, drawn at each space.
fn check(height: usize, rows: &[(&str, u64)]) {
    for (keys, top) in rows {
        let mut vim = on(&"x\n".repeat(100));
        let mut shown = vim.view(height);
        for keys in keys.split(' ') {
            typed(&mut vim, keys);
            shown = vim.view(height);
        }
        assert_eq!(shown.top / 2, *top, "{keys} in {height}");
    }
}

#[test]
fn a_jump_in_an_even_window() {
    check(
        10,
        &[
            ("60G", 55),
            ("11G", 1),
            ("12G", 2),
            ("14G", 4),
            ("15G", 5),
            ("20G", 14),
            ("21G", 15),
            ("22G", 17),
            ("60G 57G", 55),
            ("60G 50G", 45),
            ("60G 54G", 53),
            ("60G 53G", 52),
            ("60G 52G", 47),
            ("60G 51G", 46),
            ("100G", 90),
            ("100G 96G", 90),
            ("100G 89G", 88),
            ("95G", 90),
            ("60G 71G", 65),
            ("60G 76G", 70),
            ("60G 5j", 55),
            ("60G 16j", 70),
        ],
    );
}

#[test]
fn a_jump_in_an_odd_window() {
    check(
        11,
        &[
            ("60G", 54),
            ("11G", 0),
            ("12G", 1),
            ("14G", 3),
            ("15G", 4),
            ("20G", 14),
            ("21G", 15),
            ("22G", 16),
            ("60G 57G", 54),
            ("60G 50G", 44),
            ("60G 54G", 53),
            ("60G 53G", 52),
            ("60G 52G", 51),
            ("60G 51G", 45),
            ("100G", 89),
            ("100G 96G", 89),
            ("100G 89G", 88),
            ("95G", 89),
            ("60G 71G", 60),
            ("60G 76G", 70),
            ("60G 5j", 54),
            ("60G 16j", 70),
        ],
    );
}

#[test]
fn a_jump_in_a_low_window() {
    check(
        5,
        &[
            ("60G", 57),
            ("11G", 8),
            ("12G", 9),
            ("14G", 11),
            ("15G", 12),
            ("20G", 17),
            ("21G", 18),
            ("22G", 19),
            ("60G 57G", 56),
            ("60G 50G", 47),
            ("60G 54G", 51),
            ("60G 53G", 50),
            ("60G 52G", 49),
            ("60G 51G", 48),
            ("100G", 95),
            ("100G 96G", 95),
            ("100G 89G", 86),
            ("95G", 92),
            ("60G 71G", 68),
            ("60G 76G", 73),
            ("60G 5j", 60),
            ("60G 16j", 73),
        ],
    );
}

#[test]
fn a_jump_in_a_high_window() {
    check(
        24,
        &[
            ("60G", 48),
            ("11G", 0),
            ("12G", 0),
            ("14G", 0),
            ("15G", 0),
            ("20G", 0),
            ("21G", 0),
            ("22G", 0),
            ("60G 57G", 48),
            ("60G 50G", 48),
            ("60G 54G", 48),
            ("60G 53G", 48),
            ("60G 52G", 48),
            ("60G 51G", 48),
            ("100G", 76),
            ("100G 96G", 76),
            ("100G 89G", 76),
            ("95G", 76),
            ("60G 71G", 48),
            ("60G 76G", 52),
            ("60G 5j", 48),
            ("60G 16j", 52),
        ],
    );
}

#[test]
fn a_jump_in_three_rows() {
    check(
        3,
        &[
            ("60G", 58),
            ("11G", 9),
            ("12G", 10),
            ("14G", 12),
            ("15G", 13),
            ("20G", 18),
            ("21G", 19),
            ("22G", 20),
            ("60G 57G", 55),
            ("60G 50G", 48),
            ("60G 54G", 52),
            ("60G 53G", 51),
            ("60G 52G", 50),
            ("60G 51G", 49),
            ("100G", 97),
            ("100G 96G", 94),
            ("100G 89G", 87),
            ("95G", 93),
            ("60G 71G", 69),
            ("60G 76G", 74),
            ("60G 5j", 63),
            ("60G 16j", 74),
        ],
    );
}

#[test]
fn a_jump_in_two_rows() {
    check(
        2,
        &[
            ("60G", 59),
            ("11G", 10),
            ("12G", 11),
            ("14G", 13),
            ("15G", 14),
            ("20G", 19),
            ("21G", 20),
            ("22G", 21),
            ("60G 57G", 56),
            ("60G 50G", 49),
            ("60G 54G", 53),
            ("60G 53G", 52),
            ("60G 52G", 51),
            ("60G 51G", 50),
            ("100G", 98),
            ("100G 96G", 95),
            ("100G 89G", 88),
            ("95G", 94),
            ("60G 71G", 70),
            ("60G 76G", 75),
            ("60G 5j", 64),
            ("60G 16j", 75),
        ],
    );
}

/// A window that loses rows shows its line at the edge, as the layout
/// draws it while another window has the focus.
#[test]
fn a_window_made_smaller_scrolls_no_more_than_it_must() {
    let mut vim = on(&"x\n".repeat(100));
    let _ = vim.view(20);
    typed(&mut vim, "60Gzb");
    let _ = vim.view(20);
    vim.resized(6, 80);
    assert_eq!(vim.view(6).top / 2, 54);
    typed(&mut vim, "80G");
    assert_eq!(vim.view(6).top / 2, 77);
}
