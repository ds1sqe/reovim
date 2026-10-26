//! Original construct assertions exercised through native public queries.
mod common;
use common::read;
use reovim_client_api::looks::{Look, Range};
use reovim_sdk::sgr;

/// A construct's own look, over the text it is the meaning of.
const fn over(from: u64, to: u64, style: u64) -> Look {
    Look { until: 0, from, to, style, priority: 10 }
}

/// A marker's, which the drawer conceals over the construct.
const fn hidden(from: u64, to: u64) -> Look {
    Look { until: 0, from, to, style: sgr::MARKER, priority: 20 }
}

/// Every look of `text`, the range being the whole of it.
fn whole(text: &str) -> Vec<Look> {
    read(
        text,
        &Range {
            window: reovim_client_api::NONE,
            from: 0,
            to: text.len() as u64,
        },
    )
}

#[test]
fn a_heading_is_its_text_and_its_hashes_are_markers() {
    if common::parent("a_heading_is_its_text_and_its_hashes_are_markers") {
        return;
    }
    let found = whole("# Heading\n");
    assert_eq!(found, [hidden(0, 2), over(2, 9, sgr::HEADING)]);
}

#[test]
fn six_hashes_head_and_seven_do_not() {
    if common::parent("six_hashes_head_and_seven_do_not") {
        return;
    }
    assert_eq!(whole("###### h\n").len(), 2);
    assert_eq!(whole("####### h\n"), Vec::new(), "no heading of seven");
    assert_eq!(whole("#nospace\n"), Vec::new(), "a space or nothing");
}

#[test]
fn stars_are_strong_and_emphasis_with_their_markers() {
    if common::parent("stars_are_strong_and_emphasis_with_their_markers") {
        return;
    }
    let found = whole("**bold** and *soft*\n");
    let want = [
        hidden(0, 2),
        over(2, 6, sgr::STRONG),
        hidden(6, 8),
        hidden(13, 14),
        over(14, 18, sgr::EMPHASIS),
        hidden(18, 19),
    ];
    assert_eq!(found, want);
}

#[test]
fn underscores_say_the_same_as_stars() {
    if common::parent("underscores_say_the_same_as_stars") {
        return;
    }
    let found = whole("__b__ and _s_\n");
    let want = [
        hidden(0, 2),
        over(2, 3, sgr::STRONG),
        hidden(3, 5),
        hidden(10, 11),
        over(11, 12, sgr::EMPHASIS),
        hidden(12, 13),
    ];
    assert_eq!(found, want);
}

#[test]
fn a_code_span_is_its_text_and_its_backticks_are_markers() {
    if common::parent("a_code_span_is_its_text_and_its_backticks_are_markers") {
        return;
    }
    let found = whole("use `cargo test` now\n");
    let want = [hidden(4, 5), over(5, 15, sgr::CODE), hidden(15, 16)];
    assert_eq!(found, want);
}

#[test]
fn a_star_inside_a_code_span_is_text() {
    if common::parent("a_star_inside_a_code_span_is_text") {
        return;
    }
    let found = whole("`*x*` here\n");
    let want = [hidden(0, 1), over(1, 4, sgr::CODE), hidden(4, 5)];
    assert_eq!(found, want, "no nesting beyond a code span");
}

#[test]
fn a_link_is_its_text_and_its_url_is_a_marker() {
    if common::parent("a_link_is_its_text_and_its_url_is_a_marker") {
        return;
    }
    let found = whole("see [the docs](http://x) now\n");
    let want = [hidden(4, 5), over(5, 13, sgr::LINK), hidden(13, 24)];
    assert_eq!(found, want);
}

#[test]
fn a_quote_is_the_text_after_its_marker() {
    if common::parent("a_quote_is_the_text_after_its_marker") {
        return;
    }
    let found = whole("> quoted\n");
    assert_eq!(found, [hidden(0, 2), over(2, 8, sgr::QUOTE)]);
}

#[test]
fn a_rule_line_is_all_rule_and_no_marker() {
    if common::parent("a_rule_line_is_all_rule_and_no_marker") {
        return;
    }
    assert_eq!(whole("---\n"), [over(0, 3, sgr::RULE)]);
    assert_eq!(whole("***\n"), [over(0, 3, sgr::RULE)]);
    assert_eq!(whole("___\n"), [over(0, 3, sgr::RULE)]);
}

#[test]
fn a_fence_covers_its_lines_and_parses_nothing_inside() {
    if common::parent("a_fence_covers_its_lines_and_parses_nothing_inside") {
        return;
    }
    let found = whole("```rust\nlet *x* = 1;\n```\n");
    let want = [
        over(0, 7, sgr::FENCE),
        hidden(0, 3),
        over(8, 20, sgr::FENCE),
        over(21, 24, sgr::FENCE),
        hidden(21, 24),
    ];
    assert_eq!(found, want);
}

#[test]
fn a_fence_nobody_closed_runs_to_the_end() {
    if common::parent("a_fence_nobody_closed_runs_to_the_end") {
        return;
    }
    let found = whole("```\nstill\n");
    let want = [over(0, 3, sgr::FENCE), hidden(0, 3), over(4, 9, sgr::FENCE)];
    assert_eq!(found, want);
}

#[test]
fn a_fence_of_more_than_three_hides_all_of_them() {
    if common::parent("a_fence_of_more_than_three_hides_all_of_them") {
        return;
    }
    let found = whole("````rust\nin\n````\n");
    let want = [
        over(0, 8, sgr::FENCE),
        hidden(0, 4),
        over(9, 11, sgr::FENCE),
        over(12, 16, sgr::FENCE),
        hidden(12, 16),
    ];
    assert_eq!(found, want);
}

#[test]
fn a_tilde_fence_is_a_fence() {
    if common::parent("a_tilde_fence_is_a_fence") {
        return;
    }
    let found = whole("~~~\nin\n~~~\n");
    let want = [
        over(0, 3, sgr::FENCE),
        hidden(0, 3),
        over(4, 6, sgr::FENCE),
        over(7, 10, sgr::FENCE),
        hidden(7, 10),
    ];
    assert_eq!(found, want);
}

#[test]
fn a_list_marker_stays_as_it_is() {
    if common::parent("a_list_marker_stays_as_it_is") {
        return;
    }
    let found = whole("- *item*\n");
    let want = [hidden(2, 3), over(3, 7, sgr::EMPHASIS), hidden(7, 8)];
    assert_eq!(found, want, "the dash is no look of its own");
    assert_eq!(whole("* plain star\n"), Vec::new());
    assert_eq!(whole("1. a\n"), Vec::new());
    let starred = whole("* a * b\n");
    assert_eq!(starred, Vec::new(), "a list's own star opens nothing");
}

#[test]
fn a_marker_that_closes_nowhere_is_text() {
    if common::parent("a_marker_that_closes_nowhere_is_text") {
        return;
    }
    assert_eq!(whole("a ` b\n"), Vec::new(), "one backtick");
    assert_eq!(whole("a [b c\n"), Vec::new(), "a bracket, no url");
    assert_eq!(whole("a [b](c\n"), Vec::new(), "a url, no close");
    assert_eq!(whole("a [b] (c)\n"), Vec::new(), "a url not its own");
    assert_eq!(whole("a * b\n"), Vec::new(), "one star");
    assert_eq!(whole("a **** b\n"), Vec::new(), "and no text between");
}

#[test]
fn only_the_lines_the_range_meets_are_answered() {
    if common::parent("only_the_lines_the_range_meets_are_answered") {
        return;
    }
    let text = "# A\n# B\n# C\n";
    let found =
        read(text, &Range { window: reovim_client_api::NONE, from: 4, to: 7 });
    assert_eq!(found, [hidden(4, 6), over(6, 7, sgr::HEADING)]);
}
