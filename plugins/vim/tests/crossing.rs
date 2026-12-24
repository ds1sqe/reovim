//! `:s`, `:g` and an address whose pattern runs over the end of a line:
//! the text and the cursor of each row as Neovim 0.13 leaves them, typed
//! into it.

mod common;

use common::{Vim, typed};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{Effect, Vim as Engine, ex_parts};

type Lines = (usize, usize);

/// Every line there is, and more: `lines` ends at the text's last.
const ALL: Lines = (0, 99);

fn run(vim: &mut Vim, lines: Lines, spec: &str) -> Effect {
    vim.ran(|vim| vim.substitute(lines, spec))
}

fn left(text: &str, lines: Lines, spec: &str) -> (String, Lines) {
    let mut vim = common::on(text);
    run(&mut vim, lines, spec);
    (vim.text().into(), vim.position())
}

fn all_leave(rows: &[(&str, Lines, &str, &str, Lines)]) {
    for &(text, lines, spec, want, cursor) in rows {
        let left = left(text, lines, spec);
        assert_eq!(left, (want.into(), cursor), "{text:?} {lines:?} {spec}");
    }
}

#[test]
fn a_match_over_a_line_break_joins_its_lines() {
    let (abs, blank) = ("ab\nab\nab\n", "one\n\n\ntwo\n\n");
    all_leave(&[
        // The break at the start, in the middle and at the end.
        (abs, ALL, "\\nab/Y/", "abYY\n", (0, 0)),
        (abs, ALL, "b\\na/X/", "aXXb\n", (0, 0)),
        (abs, ALL, "\\n/,/", "ab,ab,ab,\n", (0, 0)),
        (abs, ALL, "x*\\n/-/", "ab-ab-ab-\n", (0, 0)),
        ("a\nb\na\nb\n", ALL, "a\\nb/X/g", "X\nX\n", (1, 0)),
        // The rest of the joined line is searched, with and without `g`.
        ("a\nb\na\nb\n", ALL, "b\\n\\?/X/", "a\nXa\nX\n", (2, 0)),
        (abs, ALL, "b\\n\\?/X/g", "aXaXaX\n", (0, 0)),
        (abs, ALL, "b\\|\\n/-/g", "a--a--a--\n", (0, 0)),
        // Empty lines, and more than one break in a match.
        (blank, ALL, "\\n\\n/\\r/g", "one\n\ntwo\n\n", (3, 0)),
        (blank, ALL, "\\n\\+/;/", "one;two;\n", (0, 0)),
        (blank, ALL, "^\\n//", "one\ntwo\n\n", (2, 0)),
        (blank, ALL, "\\n$/Z/", "oneZZ\ntwoZZ\n", (1, 0)),
        ("\n\n\n", ALL, "\\n\\n/\\r/", "\n\n", (1, 0)),
        // Breaks put in, and the match itself with its break.
        (abs, ALL, "\\n/\\r\\r/", "ab\n\nab\n\nab\n\n\n", (6, 0)),
        (abs, ALL, "\\n/[&]/", "ab[\n]ab[\n]ab[\n]\n", (3, 0)),
        (abs, ALL, "\\(b\\)\\n\\(.\\)/\\2\\1/g", "aababb\n", (0, 0)),
        ("hé\n界x\n", ALL, "é\\n界/<&>/", "h<é\n界>x\n", (1, 0)),
        // The atoms with a break as one more char.
        ("a\nb a b\n", ALL, "a\\_sb/X/g", "X X\n", (0, 0)),
        (blank, ALL, "\\_s\\+/ /g", "one two \n", (0, 0)),
        (blank, ALL, "\\_s*$//", "one\ntwo\n", (1, 0)),
        (abs, ALL, "a\\_.*b/X/", "X\n", (0, 0)),
        (abs, ALL, "\\_[^b]/_/g", "_b__b__b_\n", (0, 0)),
        (abs, ALL, "[ \\n]/_/g", "ab_ab_ab_\n", (0, 0)),
        (blank, ALL, "[^b]\\n/_/g", "on_\n\ntw_\n", (2, 0)),
        // A `^` in the pattern stands at the old line's start.
        (abs, ALL, "\\n^a/Q/", "abQbQb\n", (0, 0)),
        // The cursor goes to the last line the match left.
        ("ab\n\n", (0, 0), "\\_.*/\\r/", "\n\n", (1, 0)),
        // With a flag it is no join, and the cursor not on a seam.
        ("ab\ncd\nef\n", (0, 1), "\\n//i", "abcdef\n", (0, 0)),
        // None: nothing moves.
        (abs, ALL, "a\\nb/X/", abs, (0, 0)),
    ]);
}

/// What a match leaves of its last line stands on a line that begins with
/// something else now.
#[test]
fn the_rest_of_a_joined_line_does_not_begin_a_line() {
    all_leave(&[
        ("ab\nab\n", ALL, "\\n\\|^a/-/g", "-b-ab-\n", (0, 0)),
        ("a\nb\n", ALL, "\\n\\|\\<b/x/g", "axbx\n", (0, 0)),
        ("a\n\nb\n", ALL, "^\\n\\|^b/x/g", "a\nxb\n", (1, 0)),
        ("a\n\nb\n", ALL, "^\\n\\|^b//g", "a\n\n", (1, 0)),
    ]);
}

#[test]
fn a_range_ends_the_search_but_not_a_match() {
    let (abs, blank) = ("ab\nab\nab\nab\n", "x\n\n\ny\nz\n");
    all_leave(&[
        (abs, (0, 0), "b\\na/X/g", "aXb\nab\nab\n", (0, 0)),
        (abs, (0, 1), "\\n/-/", "ab-ab-ab\nab\n", (0, 0)),
        (abs, (1, 2), "b\\na/X/", "ab\naXXb\n", (1, 0)),
        (abs, (3, 3), "\\n/-/", "ab\nab\nab\nab-\n", (3, 0)),
        (abs, (3, 3), "b\\na/X/", abs, (0, 0)),
        (blank, (1, 1), "\\n\\n/\\r/g", "x\n\ny\nz\n", (2, 0)),
        (blank, (2, 9), "\\n/-/", "x\n\n-y-z-\n", (2, 0)),
        // A last line without its newline ends a line all the same.
        ("ab\nab", ALL, "\\n/,/", "ab,ab,", (0, 0)),
        ("ab\nab", ALL, "\\n/\\r/", "ab\nab\n\n", (2, 0)),
        ("ab\nab", (1, 1), "b\\n/X/", "ab\naX", (1, 0)),
    ]);
}

/// `:s/\n//` is `gJ` over the range: the cursor stays on the last seam.
#[test]
fn a_break_for_nothing_joins_as_gj_does() {
    let text = "ab\nab\n\nab\n";
    all_leave(&[
        (text, ALL, "\\n//", "ababab\n", (0, 4)),
        (text, ALL, "\\n//g", "ababab\n", (0, 4)),
        (text, (1, 1), "\\n//", "ab\nab\nab\n", (1, 1)),
        (text, (3, 3), "\\n//", text, (3, 0)),
        ("ab\nab", ALL, "\\n//", "abab", (0, 2)),
        ("\n\n\n", ALL, "\\n//", "\n", (0, 0)),
    ]);
}

/// The line every mark stands on, or none.
fn marks(text: &str, lines: Lines, spec: &str) -> Vec<(char, Lines)> {
    let mut vim = common::on(text);
    for name in ('a'..='h').take(vim.line_count()) {
        typed(&mut vim, &format!("lm{name}0j"));
    }
    run(&mut vim, lines, spec);
    let mut marks = vim.marks();
    marks.retain(|(name, ..)| name.is_ascii_lowercase());
    let place = |(name, at, _)| -> (char, Lines) {
        let at: reovim_plugin_vim::Pos = at;
        (name, (at.line, at.column))
    };
    marks.into_iter().map(place).collect()
}

#[test]
fn marks_go_with_the_lines_a_match_takes_and_along_with_a_join() {
    let text = "aa\nbb\ncc\ndd\nee\n";
    let taken = [('a', (0, 1)), ('b', (1, 1)), ('d', (2, 1)), ('e', (3, 1))];
    assert_eq!(marks(text, (1, 1), "\\n/-/"), taken);
    let put = [('a', (0, 1)), ('b', (1, 1)), ('d', (4, 1)), ('e', (5, 1))];
    assert_eq!(marks(text, (1, 1), "b\\nc/\\r\\r/"), put);
    let far = [('a', (0, 1)), ('e', (1, 1))];
    assert_eq!(marks(text, (0, 2), "\\n/,/"), far);
    let twice = [('a', (0, 1)), ('c', (1, 1)), ('e', (2, 1))];
    assert_eq!(
        marks(text, ALL, "\\([bd]\\)\\([bd]\\)\\|a\\nb\\|c\\nd/x/"),
        twice
    );
    let joined = [
        ('a', (0, 1)),
        ('b', (1, 1)),
        ('c', (1, 3)),
        ('d', (1, 5)),
        ('e', (2, 1)),
    ];
    assert_eq!(marks(text, (1, 2), "\\n//"), joined);
}

/// A second window, a jump and the folds follow the lines.
#[test]
fn a_window_and_a_fold_below_keep_their_line() {
    let text = "a\nb\nc\nd{{{\ne}}}\nf\ng\n";
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, text.as_bytes(), 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "G");
    vim.activate_window(Rd(1)).unwrap();
    vim.set("foldmethod=marker foldlevel=0");
    typed(&mut vim, "gg");
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    assert_eq!(folds.iter().map(|fold| fold.line).collect::<Vec<_>>(), [3]);
    run(&mut vim, (0, 1), "\\n/,/");
    assert_eq!(vim.text(), "a,b,c\nd{{{\ne}}}\nf\ng\n");
    assert_eq!(vim.window_view(Rd(2)).unwrap().cursor, 18);
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    assert_eq!(folds.iter().map(|fold| fold.line).collect::<Vec<_>>(), [1]);
}

/// `spec` as a `:g` or, `invert`, a `:v` over the text; its command is a
/// `:s` or a `:d`.
fn global(text: &str, spec: &str, invert: bool) -> (String, Lines) {
    let mut vim = common::on(text);
    assert!(vim.picked(ALL, spec, invert), "{spec}");
    while !vim.ringing()
        && let Some(Effect::Command(command)) = vim.next_marked()
    {
        let (range, name, _, tail) = ex_parts(&command.line);
        vim.ran(|vim| {
            let lines = vim.lines_of(range).unwrap();
            match name {
                "s" => vim.substitute(lines, tail.trim_start_matches('/')),
                _ => vim.delete(lines, tail),
            }
        });
    }
    vim.unpicked();
    (vim.text().into(), vim.position())
}

/// Each marked line is a range of its own, and a line that a match took is
/// marked no more.
#[test]
fn a_global_joins_from_each_line_that_is_left() {
    let text = "x1\nx2\ny3\nx4\nx5\nx6\n";
    for (spec, invert, want, cursor) in [
        ("/x/s/\\n//", false, "x1x2\ny3\nx4x5\nx6\n", (3, 0)),
        ("/x/s/\\n/-/g", false, "x1-x2\ny3\nx4-x5\nx6-\n", (3, 0)),
        ("/x/s/\\d\\nx/+/", false, "x+2\ny3\nx+5\nx6\n", (3, 0)),
        ("/x/s/\\n//", true, "x1\nx2\ny3x4\nx5\nx6\n", (2, 2)),
        ("/x/s/\\n/\\r\\r/", false, "x1\n\nx2\ny3\nx4\n\nx5\nx6\n\n\n", (9, 0)),
        // The lines are chosen, and an address found, the same way.
        ("/2\\ny/d", false, "x1\ny3\nx4\nx5\nx6\n", (1, 0)),
        ("/\\d\\nx/d", true, "x1\ny3\nx4\nx5\n", (3, 0)),
        ("/^x1/s/$\\n/;/", false, "x1;x2\ny3\nx4\nx5\nx6\n", (0, 0)),
    ] {
        assert_eq!(global(text, spec, invert), (want.into(), cursor), "{spec}");
    }
    let unended = "x1\nx2\ny3\nx4\nx5\nx6";
    let left = "x1,x2\ny3\nx4,x5\nx6,";
    assert_eq!(global(unended, "/\\dx*\\n/s/x\\d\\n/&/", false).1.0, 6);
    assert_eq!(global(unended, "/x/s/\\n/,/", false), (left.into(), (3, 0)));
}

#[test]
fn an_address_finds_a_pattern_over_a_line_break() {
    let mut vim = common::on("x1\nx2\ny3\nx4");
    assert_eq!(vim.lines_of("/3\\nx/").unwrap(), (2, 2));
    typed(&mut vim, "G");
    assert_eq!(vim.lines_of("?2\\ny?").unwrap(), (1, 1));
    assert_eq!(vim.lines_of("1,/4\\n/").unwrap(), (0, 3), "the last line");
}

/// The work gives the frame back inside a joined line, and what a stop
/// leaves there is whole.
#[test]
fn a_joined_line_is_built_over_frames_and_stands_when_stopped() {
    let begun = |spec: &str, turns: usize| {
        let mut vim = common::on("a\nb\nc\nd\n");
        vim.substitution(ALL, spec).unwrap();
        for _ in 0..turns {
            assert!(!vim.work(&mut || false), "{spec}: more is left");
        }
        vim
    };
    for (spec, left) in [
        ("\\n/,/", "a,b,c\nd\n"),
        ("\\n//", "abc\nd\n"),
        ("a\\nb/x/", "x\nc\nd\n"),
    ] {
        let mut vim = begun(spec, 2);
        vim.ran(Engine::stopped);
        assert_eq!(vim.text(), left, "{spec}");
    }
    let mut vim = begun("\\n/,/", 3);
    assert!(vim.work(&mut || false), "the last line ends it");
    vim.ran(Engine::substituted);
    assert_eq!(vim.text(), "a,b,c,d,\n");
}

/// An empty match right behind the one before it is none, as in Neovim.
#[test]
fn an_empty_match_right_after_a_match_is_none() {
    all_leave(&[
        ("ab\n", ALL, "a*/-/g", "-b\n", (0, 0)),
        ("baac\n", ALL, "a*/-/g", "-b-c\n", (0, 0)),
        ("ab\n", ALL, "x*/-/g", "-a-b\n", (0, 0)),
        ("ab\n", ALL, "b*/-/g", "-a-\n", (0, 0)),
    ]);
}
