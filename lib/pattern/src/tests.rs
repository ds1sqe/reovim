use alloc::string::String;
use alloc::vec;

use super::{Captures, Pattern, Scan, Spent, expand};

fn parse(source: &str) -> Pattern {
    Pattern::parse(source, false, false).unwrap()
}

/// `scan` walked by hand from each `Scan::Paused(at)`, a fresh
/// budget each time, answering as `find` does: `find`'s own loop,
/// done outside it, so a caller of `scan` can be checked against
/// `find` at any budget.
fn chained(
    pattern: &Pattern,
    text: &str,
    from: usize,
    budget: usize,
) -> Result<Option<(usize, usize, Captures)>, Spent> {
    let mut at = from;
    loop {
        let mut left = budget;
        match pattern.scan(text, at, text.len(), &mut left)? {
            Scan::Match(at, end, caps) => return Ok(Some((at, end, caps))),
            Scan::None => return Ok(None),
            Scan::Paused(resume) => at = resume,
        }
    }
}

/// `pattern.find(text, from)`, after checking that `chained`
/// agrees at a few budgets: every pattern the crate tests goes
/// through here, so `scan`'s bounded walk is exercised the way
/// every caller of `find` uses it.
fn find(
    pattern: &Pattern,
    text: &str,
    from: usize,
) -> Result<Option<(usize, usize, Captures)>, Spent> {
    let answer = pattern.find(text, from);
    for budget in [1, 7, 1000] {
        assert_eq!(
            chained(pattern, text, from, budget),
            answer,
            "budget {budget}"
        );
    }
    answer
}

fn found(pattern: &str, text: &str) -> Option<(usize, usize)> {
    let pattern = parse(pattern);
    let found = find(&pattern, text, 0).expect("a budget to spare");
    found.map(|(a, b, _)| (a, b))
}

fn folded(pattern: &str, ic: bool, scs: bool, text: &str) -> Option<usize> {
    let pattern = Pattern::parse(pattern, ic, scs)?;
    find(&pattern, text, 0).expect("a budget to spare").map(|m| m.0)
}

#[test]
fn the_subset_parses_and_the_rest_is_refused() {
    for bad in [
        "a\\{2}",
        "\\zs",
        "\\(ab",
        "[ab",
        "a\\@!",
        "\\%d",
        "\\(a\\)\\1",
        "\\vfoo",
        "\\Vfoo",
        "\\mfoo",
        "\\Mfoo",
    ] {
        assert!(Pattern::parse(bad, false, false).is_none(), "{bad}");
    }
    assert_eq!(found("\\\\v", "a\\v"), Some((1, 3)), "a backslash, then a v");
    let good = [
        "a.c",
        "^ab$",
        "[a-z_]\\+",
        "\\d\\D\\w\\W\\s\\S",
        "\\<w\\>",
        "\\(a\\|b\\)*",
        "a\\?b",
        "x\\n",
        "\\t",
        "",
        "$",
        "a^",
    ];
    for pattern in good {
        assert!(Pattern::parse(pattern, false, false).is_some(), "{pattern}");
    }
}

#[test]
fn a_scan_stops_at_its_bounds() {
    let c = parse("c");
    assert_eq!(c.scan("abcabc", 0, 1, &mut 10), Ok(Scan::None));
    assert_eq!(
        c.scan("abcabc", 0, 2, &mut 10),
        Ok(Scan::Match(2, 3, vec![Some((2, 3))]))
    );
    let bc = parse("bc");
    assert_eq!(
        bc.scan("abcabc", 0, 1, &mut 10),
        Ok(Scan::Match(1, 3, vec![Some((1, 3))])),
        "a match may end past `upto`"
    );
    let star = parse("x*");
    assert_eq!(
        star.scan("abc", 3, 3, &mut 10),
        Ok(Scan::Match(3, 3, vec![Some((3, 3))])),
        "an empty match at the text's end"
    );
    let z = parse("z");
    let mut budget = 2;
    assert_eq!(z.scan("abc", 0, 3, &mut budget), Ok(Scan::Paused(2)));
    assert_eq!(budget, 0, "a budget of 2 spends to the pause");
    let mut spent = 0;
    assert_eq!(
        z.scan("abc", 0, 3, &mut spent),
        Ok(Scan::Paused(0)),
        "a budget of 0 tries nothing"
    );
    assert_eq!(
        z.scan("abc", 4, 3, &mut 10),
        Ok(Scan::None),
        "`from` past `upto`"
    );
    // "aéb": a=0 (1B), é=1 (2B, bytes 1..3), b=3 (1B); `upto` 2
    // falls inside é, so the walk must not step past it to try an
    // attempt at 3, where "b" would otherwise match.
    let b = parse("b");
    assert_eq!(
        b.scan("a\u{e9}b", 0, 2, &mut 10),
        Ok(Scan::None),
        "a bound inside a char is never stepped past"
    );
}

#[test]
fn atoms_match_what_they_name() {
    assert_eq!(found("a.c", "xabcx"), Some((1, 4)));
    assert_eq!(found("a.c", "a\nc"), None, "`.` is not a newline");
    assert_eq!(found("^ab", "xab\nab"), Some((4, 6)));
    assert_eq!(found("b$", "ab\nb"), Some((1, 2)));
    assert_eq!(found("a^", "a^"), Some((0, 2)), "`^` later is a char");
    assert_eq!(found("[b-d]\\+", "abcde"), Some((1, 4)));
    assert_eq!(found("[^a-c]", "abcd"), Some((3, 4)));
    assert_eq!(found("[]a]", "x]"), Some((1, 2)), "a first `]` is one");
    assert_eq!(found("[a\\]]", "]"), Some((0, 1)), "escaped in a class");
    assert_eq!(found("\\d\\+", "ab12c"), Some((2, 4)));
    assert_eq!(found("\\D", "12c"), Some((2, 3)));
    assert_eq!(found("\\w\\+", "--ab_1-"), Some((2, 6)));
    assert_eq!(found("\\W", "ab-"), Some((2, 3)));
    assert_eq!(found("\\s\\S", "a \tb"), Some((2, 4)));
    assert_eq!(found("\\<is\\>", "this is"), Some((5, 7)));
    assert_eq!(found("x\\n", "ax\nb"), Some((1, 3)));
    assert_eq!(found("\\t", "a\tb"), Some((1, 2)));
    assert_eq!(found("a\\.b", "a.b ab"), Some((0, 3)));
    assert_eq!(found("é.", "aéb"), Some((1, 4)), "chars, not bytes");
}

/// Recorded from nvim 0.12.5: `\w` is `[0-9A-Za-z_]` and nothing
/// else, whatever the encoding, so every multibyte char is one
/// char that `\W` takes.
#[test]
fn a_word_char_is_ascii_as_nvims_is() {
    assert_eq!(found("\\wb", "aéb abc"), Some((5, 7)), "not `éb`");
    assert_eq!(found("\\w", "é"), None, "`é` is not `\\w`");
    assert_eq!(found("\\w", "漢字ab"), Some((6, 7)));
    assert_eq!(found("\\W", "ab漢"), Some((2, 5)), "a char, not a byte");
    assert_eq!(found("\\w\\+", "a漢b"), Some((0, 1)), "a run stops at it");
    assert_eq!(found("\\w", "_9Z"), Some((0, 1)));
}

/// `\<` and `\>` are nvim's, which compares the two chars'
/// classes rather than asking twice whether a char is a keyword
/// char. Recorded from nvim 0.12.5, whose `substitute(s, '\<',
/// '|', 'g')` marks `a漢b` as `|a|漢|b`, `aéb` as `|aéb` and
/// `aªb` as `|aª|b`.
#[test]
fn a_word_bound_is_nvims_keyword_class() {
    assert_eq!(found("\\<is\\>", "this is"), Some((5, 7)));
    assert_eq!(found("\\<é", "aé é"), Some((4, 6)), "`é` is a letter");
    assert_eq!(found("\\<ß", "aß ß"), Some((4, 6)), "so is `ß`");
    assert_eq!(found("\\<ª", "xª ª"), None, "`ª` is punctuation");
    assert_eq!(found("\\<µ", "aµ µ"), Some((4, 6)), "`µ` is a letter");
    assert_eq!(found("\\<漢", "a漢 漢"), Some((1, 4)), "another class");
    assert_eq!(found("\\<가", "a가 가"), Some((1, 4)));
    assert_eq!(found("\\<😀", "a😀 😀"), Some((1, 5)));
    assert_eq!(found("\\<。", "a。 。"), None, "`。` is punctuation");
    assert_eq!(found("\\<b", "a漢b"), Some((4, 5)), "a class ends a word");
    assert_eq!(found("漢\\>", "a漢b"), Some((1, 4)), "and starts one");
    assert_eq!(found("a\\>", "aéb"), None, "`é` is the same class");
}

#[test]
fn quantifiers_backtrack_and_zero_width_atoms_match_once() {
    assert_eq!(found("a*ab", "aaab"), Some((0, 4)));
    assert_eq!(found("a\\+", "baa"), Some((1, 3)));
    assert_eq!(found("ab\\?c", "ac abc"), Some((0, 2)));
    assert_eq!(found("ab\\=c", "abc"), Some((0, 3)));
    assert_eq!(found("^*a", "a"), Some((0, 1)));
    assert_eq!(found("x*", "abc"), Some((0, 0)), "an empty match");
    let star = parse("a*");
    let (start, end, caps) = find(&star, "bbb", 1).unwrap().unwrap();
    assert_eq!((start, end, caps), (1, 1, vec![Some((1, 1))]));
    assert_eq!(find(&parse("z"), "abc", 0), Ok(None));
    assert_eq!(parse("b").match_at("abc", 0), Ok(None), "exactly there");
    let at = parse("b").match_at("abc", 1).unwrap().map(|m| m.0);
    assert_eq!(at, Some(2));
}

#[test]
fn groups_alternate_and_capture() {
    let pattern = parse("\\(foo\\|ba\\(r\\|z\\)\\)!");
    let (start, end, caps) = find(&pattern, "xbaz!", 0).unwrap().unwrap();
    assert_eq!((start, end), (1, 5));
    assert_eq!(caps, vec![Some((1, 5)), Some((1, 4)), Some((3, 4))]);
    let text = expand("[&|\\1|\\2|\\0]", "xbaz!", &caps);
    assert_eq!(text, "[baz!|baz|z|baz!]");
    let (_, _, caps) = find(&pattern, "foo!", 0).unwrap().unwrap();
    assert_eq!(caps[2], None, "an alternative not taken holds nothing");
    assert_eq!(expand("\\2-", "foo!", &caps), "-");
    assert_eq!(found("a\\|b", "cb"), Some((1, 2)));
    assert_eq!(found("\\(ab\\)*c", "ababc"), Some((0, 5)));
}

#[test]
fn a_group_gives_back_what_follows_it_needs() {
    assert_eq!(found("\\(a\\|ab\\)c", "abc"), Some((0, 3)));
    assert_eq!(found("\\(a\\|ab\\)\\(c\\|bc\\)", "abc"), Some((0, 3)));
    assert_eq!(found("\\(a*\\)ab", "aab"), Some((0, 3)));
    assert_eq!(found("\\(a\\|aa\\)*$", "aaa"), Some((0, 3)));
    let caps = find(&parse("\\(a*\\)ab"), "aab", 0).unwrap().unwrap().2;
    assert_eq!(caps[1], Some((0, 1)), "the group gave back an `a`");
}

#[test]
fn a_rejected_attempt_leaves_its_captures_as_they_were() {
    let found = find(&parse("\\(\\(a\\)x\\|ab\\)"), "ab", 0);
    let caps = found.unwrap().unwrap().2;
    assert_eq!(caps[2], None, "the alternative that failed holds none");
    assert_eq!(expand("[\\2]", "ab", &caps), "[]");
}

#[test]
fn a_long_plain_line_costs_no_budget() {
    let mut line: String = core::iter::repeat_n('a', 1 << 20).collect();
    line.push('x');
    let end = line.len();
    assert_eq!(found(".*x", &line), Some((0, end)), "a megabyte of `.`");
    assert_eq!(found("a*x", &line), Some((0, end)));
    assert_eq!(found("\\w\\+x", &line), Some((0, end)));
}

#[test]
fn a_pattern_that_ran_out_is_not_a_pattern_that_is_missing() {
    let text: String = core::iter::repeat_n('a', 30).collect();
    let spent = find(&parse("\\(a*\\)*b"), &text, 0);
    let missing = find(&parse("zzz"), &text, 0);
    assert_ne!(spent, missing, "a spent attempt must not read as none");
}

#[test]
fn what_no_budget_can_match_says_spent_and_does_not_hang() {
    let text: String = core::iter::repeat_n('a', 30).collect();
    assert_eq!(find(&parse("\\(a*\\)*b"), &text, 0), Err(Spent));
    assert_eq!(found("\\(a*\\)*b", "aaab"), Some((0, 4)));
    assert_eq!(found("\\(x*\\)*", "abc"), Some((0, 0)), "empty, once");
    assert_eq!(found("\\(\\)*x", "x"), Some((0, 1)));
    let deep: String = core::iter::repeat_n("\\(", 500)
        .chain(core::iter::once("a"))
        .chain(core::iter::repeat_n("\\)", 500))
        .collect();
    assert!(Pattern::parse(&deep, false, false).is_none(), "too deep");
    let long: String = core::iter::repeat_n('a', 1000).collect();
    let turns = find(&parse("\\(a\\)*b"), &long, 0);
    assert_eq!(turns, Err(Spent), "more turns than the stack holds");
    assert_eq!(found("a*b", &long), None, "a plain atom has no turns");
}

#[test]
fn replacements_expand_their_escapes() {
    let caps = vec![Some((0, 2))];
    let text = expand("x\\ry\\n\\t\\\\\\&", "ab", &caps);
    assert_eq!(text, String::from("x\ny\t\\&"));
    assert_eq!(expand("\\", "ab", &caps), "\\", "a last backslash stays");
    assert_eq!(expand("\\9", "ab", &caps), "", "an unset group is empty");
    assert_eq!(expand("\\q", "ab", &caps), "q", "any other is itself");
}

#[test]
fn case_folds_by_option_or_flag() {
    assert_eq!(folded("ab", true, false, "xAB"), Some(1));
    assert_eq!(folded("Ab", true, true, "ab"), None, "smartcase");
    assert_eq!(folded("ab", true, true, "AB"), Some(0));
    assert_eq!(folded("\\cAB", false, false, "ab"), Some(0));
    assert_eq!(folded("\\Cab", true, false, "AB"), None);
    assert_eq!(folded("[a-c]", true, false, "B"), Some(0), "a class too");
    assert_eq!(folded("ab", false, false, "AB"), None);
}
