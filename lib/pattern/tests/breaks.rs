//! Atoms that take a line break, and `^` and `$` beside one, as Neovim
//! 0.13 matches them.

use reovim_pattern::Pattern;

fn parse(source: &str) -> Option<Pattern> {
    Pattern::parse(source, false, false)
}

/// The span of the first match.
fn found(source: &str, text: &str) -> Option<(usize, usize)> {
    let pattern = parse(source).expect(source);
    pattern.find(text, 0).unwrap().map(|found| (found.0, found.1))
}

#[test]
fn an_underscored_atom_takes_a_break_as_one_more_char() {
    for (source, text, span) in [
        ("a\\_sb", "a\nb", Some((0, 3))),
        ("a\\_sb", "a b", Some((0, 3))),
        ("a\\_sb", "axb", None),
        ("a\\_.*c", "a\nb\nc\n", Some((0, 5))),
        ("a.*c", "a\nb\nc\n", None),
        ("\\_[xy]\\+", "a\nxy\nb", Some((1, 5))),
        ("a\\_[^b]", "ab a\nb", Some((3, 5))),
        ("\\_d\\+", "a1\n2b", Some((1, 4))),
        ("\\_D\\+", "1a\n2", Some((1, 3))),
        ("\\_w\\+", " a\nb ", Some((1, 4))),
        ("\\_W\\+", "a \nb", Some((1, 3))),
        ("\\_S\\+", " a\nb ", Some((1, 4))),
        // In a class `\n` is a break and `\t` a tab, but a negated one
        // takes no break.
        ("[,\\n]b", "a\nb", Some((1, 3))),
        ("[,\\n]n", "n\nb", None),
        ("a[^\\n]", "a\nab", Some((2, 4))),
        ("[\\t]", "t\t", Some((1, 2))),
    ] {
        assert_eq!(found(source, text), span, "{source} on {text:?}");
    }
}

#[test]
fn a_line_begins_and_ends_beside_a_break() {
    for (source, text, span) in [
        ("a$\\nb", "a\nb", Some((0, 3))),
        ("a\\n^b", "a\nb", Some((0, 3))),
        ("a\\_$\\_.b", "a\nb", Some((0, 3))),
        ("a\\n\\_^b", "a\nb", Some((0, 3))),
        ("x\\_^a", "xa", None),
        // Elsewhere they are themselves.
        ("a^b", "a^b", Some((0, 3))),
        ("a$b", "a$b", Some((0, 3))),
        ("a\\n*^", "a\n^", Some((0, 3))),
    ] {
        assert_eq!(found(source, text), span, "{source} on {text:?}");
    }
}

#[test]
fn a_pattern_says_whether_it_takes_a_break() {
    for source in ["\\n", "a\\|\\(b\\n\\)", "\\_.", "\\_[a]", "[a\\n]"] {
        assert!(parse(source).unwrap().takes_break(), "{source}");
    }
    for source in ["a", "^.*$", "[^\\n]", "\\\\n", "\\_^a\\_$", "[\\\\n]"] {
        assert!(!parse(source).unwrap().takes_break(), "{source}");
    }
}

#[test]
fn an_underscore_before_anything_else_is_refused() {
    for source in ["\\_", "\\_a", "\\_x", "\\_[a", "\\_\\s"] {
        assert!(parse(source).is_none(), "{source}");
    }
}

/// The search goes on in a line that has changed before it: what stood
/// there does not count, and no match begins past the bound.
#[test]
fn a_search_goes_on_after_other_text() {
    let find = |source: &str, before: Option<&str>| {
        let pattern = parse(source).unwrap();
        let found = pattern.find_after("ab\ncd cd\ncd", (3, 8), before);
        found.unwrap().map(|found| found.0)
    };
    assert_eq!(find("\\<cd", None), Some(3));
    assert_eq!(find("\\<cd", Some("x")), Some(6), "within a word");
    assert_eq!(find("\\<cd", Some("x ")), Some(3));
    assert_eq!(find("^cd", Some("x")), None, "the next line is past 8");
    assert_eq!(find("^cd", Some("")), Some(3));
    assert_eq!(find("\\>", Some("x")), Some(5));
    assert_eq!(find("\\>\\s\\|\\>", Some("x")), Some(5));
    assert_eq!(find("$", None), Some(8), "the bound itself is within");
}
