use super::*;
use alloc::vec;

fn tokens(text: &[u8]) -> Vec<(u64, u8)> {
    text.iter().copied().enumerate().map(|(i, b)| (i as u64, b)).collect()
}

#[test]
fn nesting_cycles_and_closers_reuse_the_opening_meaning() {
    let answer = paint(&[], &tokens(b"([{<([{}])>}])"));
    let styles: Vec<_> = answer.items.iter().map(|v| v.style).collect();
    assert_eq!(
        styles,
        vec![
            sgr::RAINBOW1,
            sgr::RAINBOW2,
            sgr::RAINBOW3,
            sgr::RAINBOW4,
            sgr::RAINBOW5,
            sgr::RAINBOW6,
            sgr::RAINBOW1,
            sgr::RAINBOW1,
            sgr::RAINBOW6,
            sgr::RAINBOW5,
            sgr::RAINBOW4,
            sgr::RAINBOW3,
            sgr::RAINBOW2,
            sgr::RAINBOW1,
        ]
    );
    assert!(!answer.bounded);
}

#[test]
fn stray_closer_pops_nothing_and_eof_opener_is_colored() {
    let answer = paint(&[], &tokens(b"(]("));
    assert_eq!(answer.items, vec![colored(0, 0), colored(2, 1)]);
    let answer = paint(&[], &tokens(b"(]())"));
    assert_eq!(
        answer.items,
        vec![colored(0, 0), colored(2, 1), colored(3, 1), colored(4, 0),]
    );
}

#[test]
fn clipped_viewport_uses_seed_and_visible_last_row_opener() {
    let seed = [Opening { at: 0, close: b'}' }];
    let answer = paint(&seed, &[(100, b'['), (104, b']'), (105, b'{')]);
    assert_eq!(
        answer.items,
        vec![colored(100, 1), colored(104, 1), colored(105, 1),]
    );
}

#[test]
fn bounds_keep_only_the_valid_colored_prefix() {
    let answer = paint(&[], &tokens(&[b'('; DEPTH + 1]));
    assert!(answer.bounded);
    assert_eq!(answer.items.last(), Some(&colored(63, 63)));
    assert!(!answer.items.iter().any(|v| v.from >= 64));
    let answer = paint(&[], &tokens(b"()".repeat(257).as_slice()));
    assert!(answer.bounded);
    assert_eq!(answer.items.last(), Some(&colored(511, 0)));
    assert!(!answer.items.iter().any(|v| v.from >= 512));
}
