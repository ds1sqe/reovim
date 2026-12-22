//! `:s` over a range: one pass that leaves the text, the cursor and
//! every kept place as its lines taken one by one do.

mod common;

use common::{Vim, typed};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{Effect, PageWant, Paging, Pos, edited};

/// Every line marked, a second window near the end, and a jump.
fn vim(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), Some(Rd(30)), text.as_bytes(), 3, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "Gkl");
    vim.activate_window(Rd(1)).unwrap();
    for name in ('a'..='h').take(vim.line_count()) {
        typed(&mut vim, &format!("lm{name}0j"));
    }
    typed(&mut vim, "GmZgg");
    vim
}

fn run(vim: &mut Vim, lines: (usize, usize), spec: &str) -> Effect {
    vim.ran(|vim| vim.substitute(lines, spec))
}

type Places = (Vec<(char, Pos, Option<Rd>)>, Vec<(Pos, Option<Rd>)>);

/// The marks a person set and the jumps.
fn places(vim: &Vim) -> Places {
    let mut marks = vim.marks();
    marks.retain(|(name, ..)| name.is_ascii_alphabetic());
    (marks, vim.jumps().1)
}

fn other(vim: &Vim) -> (u64, u64) {
    let view = vim.window_view(Rd(2)).unwrap();
    (view.top, view.cursor)
}

const TEXTS: [&str; 7] = [
    "a,b\nplain\n,\n\nc,d,e\nend\n",
    "a,b\nc,d",
    "a,b\nplain\nc,",
    "x\n\n,\n\n,",
    "界,é\n\t,界\n é,\n",
    ",\n",
    "a,b\n1\n2\n3\n4\n5\nc,d\n6\n",
];

const SPECS: [&str; 12] = [
    ",/;/g",
    ",//g",
    ",/\\r/",
    ",/\\r/g",
    ",/<&&>\\r&/g",
    "^/\\r/",
    "$/\\r/",
    "^/> /",
    ".*//",
    ",/,/g",
    "[a-z]/\\r\\r/g",
    "é/界界/",
];

#[test]
fn a_range_keeps_every_place_its_lines_one_by_one_do() {
    for (text, spec) in
        TEXTS.iter().flat_map(|text| SPECS.map(|spec| (text, spec)))
    {
        let mut whole = vim(text);
        let mut single = vim(text);
        let last = whole.line_count() - 1;
        run(&mut whole, (0, last), spec);
        for line in (0..=last).rev() {
            run(&mut single, (line, line), spec);
        }
        assert_eq!(whole.text(), single.text(), "{text:?} {spec}");
        assert_eq!(places(&whole), places(&single), "{text:?} {spec}");
        assert_eq!(other(&whole), other(&single), "{text:?} {spec}");
        // The next change finds every line where it now starts.
        for vim in [&mut whole, &mut single] {
            let last = vim.line_count() - 1;
            typed(vim, "ggOnew<Esc>jdd");
            run(vim, (last, last), "$/\\r/");
        }
        assert_eq!(places(&whole).0, places(&single).0, "{text:?} {spec}");
    }
}

/// The text, the cursor and the cursor after `u`, which goes back to
/// where the line was typed, each as Neovim leaves them.
#[test]
fn the_text_the_cursor_and_undo_match_neovim() {
    type Case = (
        &'static str,
        (usize, usize),
        &'static str,
        &'static str,
        (usize, usize),
        (usize, usize),
    );
    let cases: [Case; 10] = [
        ("a\n\n", (0, 1), "^/> /", "> a\n> \n", (1, 0), (0, 0)),
        (
            "one\n two\nsix\n",
            (0, 2),
            "o/0/g",
            "0ne\n tw0\nsix\n",
            (1, 1),
            (0, 0),
        ),
        (
            "x\na,b\nc,d\nx\n",
            (0, 3),
            ",/\\r/",
            "x\na\nb\nc\nd\nx\n",
            (4, 0),
            (0, 0),
        ),
        ("a,b\nc,d", (0, 1), ",/\\r/", "a\nb\nc\nd", (3, 0), (0, 0)),
        ("a\nx", (0, 1), "x//", "a\n\n", (1, 0), (0, 0)),
        ("ab\nab\n", (0, 9), "b/[&&]/", "a[bb]\na[bb]\n", (1, 0), (0, 0)),
        ("aa\n  aa\n", (0, 1), "a/b/", "ba\n  ba\n", (1, 2), (0, 0)),
        ("aA\nAa\n", (0, 1), "a/x/gi", "xx\nxx\n", (1, 0), (0, 0)),
        (
            "a\n1\n2\na\n3\n",
            (1, 4),
            "a/bb/",
            "a\n1\n2\nbb\n3\n",
            (3, 0),
            (0, 0),
        ),
        ("a\nb\n", (1, 0), "a/b/", "a\nb\n", (0, 0), (0, 0)),
    ];
    for (text, lines, spec, want, cursor, undone) in cases {
        let mut vim = common::on(text);
        let made = run(&mut vim, lines, spec);
        assert_eq!(vim.text(), want, "{text:?} {spec}");
        assert_eq!(vim.position(), cursor, "{text:?} {spec}");
        if made == Effect::Nothing || want == text {
            continue;
        }
        typed(&mut vim, "u");
        vim.loaded(text.as_bytes());
        assert_eq!(vim.position(), undone, "undo of {text:?} {spec}");
    }
}

#[test]
fn the_changed_marks_stand_on_the_first_and_the_last_change() {
    let text = "a,b\nplain\n,\n\nc,d,e\nend\n";
    for (spec, open, close) in [
        (",/;/g", (0, 1), (4, 3)),
        (",/\\r/", (0, 1), (6, 0)),
        (",/<&&>\\r&/g", (0, 1), (7, 5)),
        ("^/> /", (0, 0), (5, 1)),
        (",/,/g", (0, 3), (4, 4)),
        ("a/x/", (0, 0), (1, 2)),
    ] {
        let mut vim = common::on(text);
        run(&mut vim, (0, 5), spec);
        let at = |name| {
            let marks = vim.marks();
            let mark = marks.iter().find(|mark| mark.0 == name).unwrap().1;
            (mark.line, mark.column)
        };
        assert_eq!((at('['), at(']')), (open, close), "{spec}");
        assert_eq!(at('.'), open, "{spec}");
    }
}

#[test]
fn a_pattern_that_gives_up_on_a_later_line_changes_nothing() {
    let text = format!("b\n{}\nc\n", "a".repeat(30));
    let mut vim = common::on(&text);
    run(&mut vim, (0, 2), r"\(a*\)*b/x/");
    assert_eq!(vim.text(), text);
    assert!(vim.notice().2.starts_with("E363:"));
}

#[test]
fn open_and_closed_folds_between_the_changed_lines_stay_so() {
    let source = "o\none {{{\no\nx }}}\ntwo {{{\no\nx }}}\no\n";
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, source.as_bytes(), 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("foldmethod=marker foldlevel=0");
    typed(&mut vim, "jzo");
    let lines = |vim: &Vim| -> Vec<u64> {
        let folds = vim.window_folds(Rd(1)).unwrap().1;
        folds.iter().map(|fold| fold.line).collect()
    };
    assert_eq!(lines(&vim), [4], "one is open and two is closed");
    run(&mut vim, (0, 7), "^o$/longer/");
    assert_eq!(lines(&vim), [4], "both stand as they were");
}

/// A fold that opens where the changed text ends keeps its state: the
/// marker right after an edit is not part of it.
#[test]
fn a_fold_marker_right_after_a_change_keeps_its_fold_open() {
    let source = "o{{{\no\n}}}\no\no{{{\no\n}}}\n";
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, source.as_bytes(), 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("foldmethod=marker foldlevel=0");
    typed(&mut vim, "zo");
    run(&mut vim, (0, 6), "^o/longer/");
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    let lines: Vec<u64> = folds.iter().map(|fold| fold.line).collect();
    assert_eq!(lines, [4], "the first stays open, the second closed");
}

/// `edits`, bottom-up, as one change, and each as its own.
fn batch(vim: &mut Vim, edits: &[(usize, usize, &str)]) -> Effect {
    vim.ran(|vim| {
        let mut made = Vec::new();
        for &(at, len, text) in edits {
            let _ = vim.replace(at, len, text.into());
            made.push(edited(at, len, text.into(), !made.is_empty()));
        }
        Effect::Edits(made)
    })
}

#[test]
fn a_batch_that_takes_a_line_break_or_touches_keeps_the_places() {
    let text = "ab\ncd\nef\ngh\n";
    for edits in [
        // `d` with the break after it, then `a`.
        [(4, 2, ""), (0, 1, "xyz")],
        // Whole lines, one right after the other.
        [(3, 3, ""), (0, 3, "")],
        [(4, 1, "1\n2"), (3, 1, "3\n4")],
        [(6, 0, "new\n"), (3, 3, "")],
    ] {
        let (mut whole, mut single) = (vim(text), vim(text));
        let Effect::Edits(made) = batch(&mut whole, &edits) else { panic!() };
        assert!(whole.whole(&made).is_some(), "{edits:?} is one");
        for edit in edits {
            batch(&mut single, &[edit]);
        }
        assert_eq!(whole.text(), single.text(), "{edits:?}");
        assert_eq!(places(&whole), places(&single), "{edits:?}");
        assert_eq!(other(&whole), other(&single), "{edits:?}");
    }
}

/// A page is part of a file: its rows are sent one by one, each to its
/// own place in the whole.
#[test]
fn a_batch_over_a_page_is_not_drawn_together() {
    let edits =
        [edited(4, 1, "x".into(), false), edited(0, 1, "x".into(), true)];
    let mut vim = common::on("aaa\nbbb\n");
    assert!(vim.whole(&edits).is_some());
    let page = Paging { first: 10, rows: 100, stride: 4 };
    let want = PageWant { line: 10, want: 0, top: 10 };
    vim.loaded_page(page, b"aaa\nbbb\n", &want).unwrap();
    assert_eq!(vim.whole(&edits), None);
}

#[test]
fn a_range_inside_a_global_moves_its_lines_and_says_nothing_of_a_miss() {
    let mut vim = common::on("a,b\nc,d\nx\n1\nx\n");
    assert!(vim.picked((0, 4), "/x/p", false));
    vim.next_marked().unwrap();
    assert_eq!(vim.position(), (2, 0));
    assert_eq!(run(&mut vim, (0, 0), "none/y/"), Effect::Nothing);
    assert_eq!(vim.notice().2, "");
    assert!(!vim.rung());
    run(&mut vim, (0, 1), ",/\\r/");
    vim.next_marked().unwrap();
    assert_eq!(vim.position(), (6, 0), "the second `x`, two lines lower");
}
