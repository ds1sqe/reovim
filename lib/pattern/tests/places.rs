//! That the room one attempt leaves to the next shows it nothing of
//! itself, and that a place told without an attempt is told as one.

use reovim_pattern::{Pattern, Scan, expand};

fn parse(source: &str) -> Pattern {
    Pattern::parse(source, false, false).unwrap()
}

/// The first match in `text`, and `[\1|\2]` as `:s` would put it.
fn replaced(source: &str, text: &str) -> (usize, usize, String) {
    let found = parse(source).find(text, 0).unwrap().unwrap();
    (found.0, found.1, expand("[\\1|\\2]", text, &found.2))
}

#[test]
fn a_capture_of_a_failed_attempt_is_not_seen_by_a_later_one() {
    // A group that captured before its attempt failed, and a match
    // further on that does not go through the group.
    assert_eq!(replaced("\\(a\\)x\\|b", "ab"), (1, 2, "[|]".into()));
    // The outer group stands in both, the inner one in the first only.
    let nested = replaced("\\(\\(a\\)\\|b\\)c", "abc");
    assert_eq!(nested, (1, 3, "[b|]".into()));
    // Turns taken and given back.
    assert_eq!(replaced("\\(a\\)*b", "aacb"), (3, 4, "[|]".into()));
    // The second group is reached by the first attempt alone.
    let second = replaced("\\(a\\|b\\)\\(c\\)*d", "accbd");
    assert_eq!(second, (3, 5, "[b|]".into()));
    // Within one attempt, an alternative after one that captured.
    let other = replaced("\\(a\\)\\(b\\)x\\|ab", "ab");
    assert_eq!(other, (0, 2, "[|]".into()));
}

#[test]
fn the_steps_of_a_failed_attempt_are_not_counted_against_the_next() {
    // More places than one attempt may spend steps.
    let text = "ab".repeat(400_000) + "ac";
    let found = parse("\\(a\\)c").find(&text, 0).unwrap().unwrap();
    assert_eq!((found.0, found.1), (800_000, 800_002));
}

#[test]
fn a_place_the_pattern_cannot_begin_at_costs_what_an_attempt_costs() {
    let scan = |source: &str, mut budget: usize| {
        let answer = parse(source).scan("abcdefx", 0, 7, &mut budget);
        (answer.unwrap(), budget)
    };
    assert_eq!(scan("x", 4), (Scan::Paused(4), 0));
    assert_eq!(scan("x\\+", 4), (Scan::Paused(4), 0));
    assert_eq!(scan("x\\|y", 4), (Scan::Paused(2), 0), "two alternatives");
    assert_eq!(scan("x\\|y", 3), (Scan::Paused(2), 0), "and never below 0");
    assert_eq!(scan("y", 100), (Scan::None, 92), "the end is a place too");
}

#[test]
fn a_pattern_that_need_not_begin_with_its_first_char_is_tried_everywhere() {
    assert_eq!(replaced("x*\\(b\\)", "ab").0, 1);
    assert_eq!(replaced("x\\?\\(b\\)", "ab").0, 1);
    assert_eq!(replaced("x\\|\\(b\\)", "ab").0, 1);
    assert_eq!(replaced("x\\|", "ab").0, 0, "an empty alternative");
    assert_eq!(replaced("\\cX", "abx").0, 2);
    assert_eq!(replaced("\\n", "ab\n").0, 2);
}

#[test]
fn giving_back_goes_a_char_at_a_time_whatever_its_length() {
    assert_eq!(replaced(".*\\(b\\)", "\u{e9}b\u{6f22}\u{e9}").1, 3);
    assert_eq!(replaced("\\W\\+\\(.\\)", "\u{e9}\u{6f22}").2, "[\u{6f22}|]");
    // Only as far as its own start: the space is not matched twice.
    assert!(parse(" \\<\\= x").find(" x", 0).unwrap().is_none());
}
