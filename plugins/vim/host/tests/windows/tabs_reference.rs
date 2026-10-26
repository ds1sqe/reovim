//! Ordered identities and selection captured from clean nvim v0.12.6.

use super::{Windows, common, read_current};
use reovim_sdk::{cell, ops, walk::ROOT};

const CASES: &[(&str, &[usize], usize, &str)] = &[
    ("gt", &[1, 2, 3, 4, 5], 4, ""),
    ("gT", &[1, 2, 3, 4, 5], 2, ""),
    ("1gt", &[1, 2, 3, 4, 5], 1, ""),
    ("2gt", &[1, 2, 3, 4, 5], 2, ""),
    ("5gt", &[1, 2, 3, 4, 5], 5, ""),
    ("8gt", &[1, 2, 3, 4, 5], 3, ""),
    ("0gt", &[1, 2, 3, 4, 5], 4, ""),
    ("1gT", &[1, 2, 3, 4, 5], 2, ""),
    ("2gT", &[1, 2, 3, 4, 5], 1, ""),
    ("5gT", &[1, 2, 3, 4, 5], 3, ""),
    ("8gT", &[1, 2, 3, 4, 5], 5, ""),
    (":tabnew<CR>", &[1, 2, 3, 6, 4, 5], 6, ""),
    (":0tabnew<CR>", &[6, 1, 2, 3, 4, 5], 6, ""),
    (":1tabnew<CR>", &[1, 6, 2, 3, 4, 5], 6, ""),
    (":3tabnew<CR>", &[1, 2, 3, 6, 4, 5], 6, ""),
    (":$tabnew<CR>", &[1, 2, 3, 4, 5, 6], 6, ""),
    (":+tabnew<CR>", &[1, 2, 3, 4, 6, 5], 6, ""),
    (":-tabnew<CR>", &[1, 2, 6, 3, 4, 5], 6, ""),
    (":tabnew tab-file<CR>", &[1, 2, 3, 6, 4, 5], 6, ""),
    (":tabclose<CR>", &[1, 2, 4, 5], 4, ""),
    (":1tabclose<CR>", &[2, 3, 4, 5], 3, ""),
    (":3tabclose<CR>", &[1, 2, 4, 5], 4, ""),
    (":$tabclose<CR>", &[1, 2, 3, 4], 3, ""),
    (":tabclose 1<CR>", &[2, 3, 4, 5], 3, ""),
    (":tabclose 5<CR>", &[1, 2, 3, 4], 3, ""),
    (":tabclose +1<CR>", &[1, 2, 3, 5], 3, ""),
    (":tabclose -1<CR>", &[1, 3, 4, 5], 3, ""),
    (":tabonly<CR>", &[3], 3, ""),
    (":1tabonly<CR>", &[1], 1, ""),
    (":$tabonly<CR>", &[5], 5, ""),
    (":tabonly 2<CR>", &[2], 2, ""),
    (":tabnext<CR>", &[1, 2, 3, 4, 5], 4, ""),
    (":tabnext 1<CR>", &[1, 2, 3, 4, 5], 1, ""),
    (":tabnext 2<CR>", &[1, 2, 3, 4, 5], 2, ""),
    (":tabnext 5<CR>", &[1, 2, 3, 4, 5], 5, ""),
    (":tabnext 8<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":2tabnext<CR>", &[1, 2, 3, 4, 5], 2, ""),
    (":tabprevious<CR>", &[1, 2, 3, 4, 5], 2, ""),
    (":tabprevious 2<CR>", &[1, 2, 3, 4, 5], 1, ""),
    (":tabprevious 5<CR>", &[1, 2, 3, 4, 5], 3, ""),
    (":tabprevious 8<CR>", &[1, 2, 3, 4, 5], 5, ""),
    (":2tabprevious<CR>", &[1, 2, 3, 4, 5], 1, ""),
    (":tabmove<CR>", &[1, 2, 4, 5, 3], 3, ""),
    (":tabmove 0<CR>", &[3, 1, 2, 4, 5], 3, ""),
    (":tabmove 1<CR>", &[1, 3, 2, 4, 5], 3, ""),
    (":tabmove 2<CR>", &[1, 2, 3, 4, 5], 3, ""),
    (":tabmove 3<CR>", &[1, 2, 3, 4, 5], 3, ""),
    (":tabmove 4<CR>", &[1, 2, 4, 3, 5], 3, ""),
    (":tabmove 5<CR>", &[1, 2, 4, 5, 3], 3, ""),
    (":tabmove 8<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":tabmove +1<CR>", &[1, 2, 4, 3, 5], 3, ""),
    (":tabmove -1<CR>", &[1, 3, 2, 4, 5], 3, ""),
    (":tabmove +3<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":tabmove -3<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":0tabmove<CR>", &[3, 1, 2, 4, 5], 3, ""),
    (":2tabmove<CR>", &[1, 2, 3, 4, 5], 3, ""),
    (":$tabmove<CR>", &[1, 2, 4, 5, 3], 3, ""),
    (":tabnext #<CR>", &[1, 2, 3, 4, 5], 5, ""),
    (":tabclose #<CR>", &[1, 2, 3, 4], 3, ""),
    (":tabonly #<CR>", &[5], 5, ""),
    (":0tabnext<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabnext 0<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":0tabprevious<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabprevious 0<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":0tabclose<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabclose 0<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":6tabclose<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabclose 6<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":0tabonly<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabonly 0<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":tabonly 6<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":6tabnew<CR>", &[1, 2, 3, 4, 5], 3, "E16:"),
    (":tabmove -2<CR>", &[3, 1, 2, 4, 5], 3, ""),
    (":tabmove +2<CR>", &[1, 2, 4, 5, 3], 3, ""),
    (":tabmove .<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":tabmove $<CR>", &[1, 2, 4, 5, 3], 3, ""),
    (":tabnext +1<CR>", &[1, 2, 3, 4, 5], 4, ""),
    (":tabnext -1<CR>", &[1, 2, 3, 4, 5], 2, ""),
    (":tabprevious -1<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":tabprevious #<CR>", &[1, 2, 3, 4, 5], 3, "E475:"),
    (":2tabnext 4<CR>", &[1, 2, 3, 4, 5], 4, ""),
    (":2tabclose 4<CR>", &[1, 2, 3, 5], 3, ""),
    (":2tabonly 4<CR>", &[4], 4, ""),
    (":2tabmove 4<CR>", &[1, 2, 4, 3, 5], 3, ""),
    (":tabn<CR>", &[1, 2, 3, 4, 5], 4, ""),
    (":tabne<CR>", &[1, 2, 3, 4, 5], 4, ""),
    (":tabp<CR>", &[1, 2, 3, 4, 5], 2, ""),
    (":tabm 0<CR>", &[3, 1, 2, 4, 5], 3, ""),
    (":tabc<CR>", &[1, 2, 4, 5], 4, ""),
    (":tabo<CR>", &[3], 3, ""),
];

#[test]
fn tab_commands_match_captured_nvim_identity_and_selection() {
    for (keys, expected, selected, error) in CASES {
        check(keys, expected, *selected, error);
    }
}

fn check(keys: &str, expected: &[usize], selected: usize, error: &str) {
    let (it, mut tui) = Windows::with_tui("tabs-nvim-reference");
    for _ in 0..4 {
        let before = it.api(read_current).unwrap();
        common::completed(&it.host, &mut tui, ":tabnew<CR>");
        let after = it.api(read_current).unwrap();
        assert_ne!(
            after.tab,
            before.tab,
            "tabnew setup: {:?}",
            it.view(after.window).status
        );
    }
    common::completed(&it.host, &mut tui, ":tabnext 3<CR>");
    let ctx = it.host.own();
    let manager = cell::resolve(&ctx, ROOT, "/self/dev/tabs").unwrap();
    let mut identities = ops::children(&ctx, manager).unwrap();
    common::completed(&it.host, &mut tui, keys);
    let current = it.api(read_current).unwrap();
    let tabs = ops::children(&ctx, manager).unwrap();
    let actual: Vec<_> = tabs
        .iter()
        .map(|tab| {
            if !identities.contains(tab) {
                identities.push(*tab);
            }
            identities.iter().position(|rd| rd == tab).unwrap() + 1
        })
        .collect();
    assert_eq!(actual, expected, "{keys}");
    let active =
        identities.iter().position(|tab| *tab == current.tab).unwrap() + 1;
    assert_eq!(active, selected, "{keys}");
    if !error.is_empty() {
        let status = it.view(current.window).status;
        assert!(status.contains(error), "{keys}: {status:?}, expected {error}");
    }
}
