//! `:g` with `:s` or `:d`: what each leaves, row by row from Neovim.

mod common;

use common::{Vim, typed};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::bins::canonical;
use reovim_plugin_vim::{Effect, ex_parts};

/// A `:` line as the host runs it; how many changes it made.
fn ex(vim: &mut Vim, line: &str) -> usize {
    let (range, name, bang, tail) = ex_parts(line);
    let name = canonical(name);
    if matches!(name, "global" | "vglobal") {
        let range = if range.is_empty() { "%" } else { range };
        let range = vim.lines_of(range).unwrap();
        return global(vim, range, tail, bang || name == "vglobal");
    }
    let made = vim.ran(|vim| {
        let lines = match vim.lines_of(range) {
            Ok(lines) => lines,
            Err(effect) => return effect,
        };
        match name {
            "substitute" => {
                vim.substitute(lines, tail.strip_prefix('/').unwrap_or(tail))
            }
            "delete" => vim.delete(lines, tail),
            _ => panic!("{line}"),
        }
    });
    usize::from(matches!(made, Effect::Edits(_)))
}

fn global(
    vim: &mut Vim,
    range: (usize, usize),
    spec: &str,
    invert: bool,
) -> usize {
    let mut changes = 0;
    vim.rung();
    if !vim.picked(range, spec, invert) {
        return 0;
    }
    while !vim.ringing()
        && let Some(Effect::Command(command)) = vim.next_marked()
    {
        changes += ex(vim, &command.line);
    }
    vim.unpicked();
    changes
}

/// The first eight lines marked `a` to `h`, "old" in register a.
fn scene(text: &str) -> Vim {
    let mut vim = common::on("old\n");
    typed(&mut vim, "\"aye");
    vim.loaded(text.as_bytes());
    for (at, name) in ('a'..='h').take(vim.line_count()).enumerate() {
        typed(&mut vim, &format!("{}G0m{name}", at + 1));
    }
    typed(&mut vim, "/e<CR>gg0");
    vim
}

/// The text Neovim leaves, the cursor, the lines of the marks `a` to `h`
/// that are left, and the line of `[` and `.`.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    (usize, usize),
    &'static str,
    usize,
);

const TEXT: &str = "one e\ntwo\nthree e\nfour e\n  five e\nsix\n";

fn left(vim: &Vim, name: char) -> Option<usize> {
    let marks = vim.marks();
    marks.iter().find(|mark| mark.0 == name).map(|mark| mark.1.line)
}

fn stands(vim: &Vim, (text, line, want, cursor, marks, last): Row) {
    let at = format!("{text:?} :{line}");
    assert_eq!(vim.text(), want, "{at}");
    assert_eq!(vim.position(), cursor, "{at}");
    let letters: Vec<String> = ('a'..='h')
        .filter_map(|name| Some(format!("{name}{}", left(vim, name)?)))
        .collect();
    assert_eq!(letters.join(" "), marks, "{at}");
    assert_eq!(left(vim, '['), Some(last), "[ {at}");
    assert_eq!(left(vim, '.'), Some(last), ". {at}");
}

const SUBSTITUTED: [Row; 22] = [
    (
        TEXT,
        "g/e/s//Y/",
        "onY e\ntwo\nthrYe e\nfour Y\n  fivY e\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (
        TEXT,
        "g/e/s/e/[&]/g",
        "on[e] [e]\ntwo\nthr[e][e] [e]\nfour [e]\n  fiv[e] [e]\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (
        TEXT,
        "g/e/s/o/0/",
        "0ne e\ntwo\nthree e\nf0ur e\n  five e\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        3,
    ),
    (
        TEXT,
        r"g/e/s/ e/\r/",
        "one\n\ntwo\nthree\n\nfour\n\n  five\n\nsix\n",
        (8, 0),
        "a0 b2 c3 d5 e7 f9",
        7,
    ),
    (
        TEXT,
        r"g/e/s/\(.\) \(.\)/\2\1/",
        "onee\ntwo\nthreee\nfouer\nf ive e\nsix\n",
        (4, 0),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (
        TEXT,
        "g/e/s/E/x/gi",
        "onx x\ntwo\nthrxx x\nfour x\n  fivx x\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (
        TEXT,
        "g!/e/s/$/!/",
        "one e\ntwo!\nthree e\nfour e\n  five e\nsix!\n",
        (5, 0),
        "a0 b1 c2 d3 e4 f5",
        5,
    ),
    (
        TEXT,
        "v/e/s/^/> /",
        "one e\n> two\nthree e\nfour e\n  five e\n> six\n",
        (5, 0),
        "a0 b1 c2 d3 e4 f5",
        5,
    ),
    (
        TEXT,
        "2,4g/e/s/e/EE/g",
        "one e\ntwo\nthrEEEE EE\nfour EE\n  five e\nsix\n",
        (3, 0),
        "a0 b1 c2 d3 e4 f5",
        3,
    ),
    (
        TEXT,
        "g/ e/s/ e/ e e/",
        "one e e\ntwo\nthree e e\nfour e e\n  five e e\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (
        TEXT,
        "g/e/su/e/E/",
        "onE e\ntwo\nthrEe e\nfour E\n  fivE e\nsix\n",
        (4, 2),
        "a0 b1 c2 d3 e4 f5",
        4,
    ),
    (TEXT, "d 2", "three e\nfour e\n  five e\nsix\n", (0, 0), "c0 d1 e2 f3", 0),
    (TEXT, "2,3d 2", "one e\ntwo\n  five e\nsix\n", (2, 2), "a0 b1 e2 f3", 2),
    (TEXT, "d a 3", "four e\n  five e\nsix\n", (0, 0), "d0 e1 f2", 0),
    ("a\nb\na", "g/a/s/a/x/", "x\nb\nx", (2, 0), "a0 b1 c2", 2),
    (
        "  a\n\tb x\n  c\n\td x",
        "g/x/s/x/y/",
        "  a\n\tb y\n  c\n\td y",
        (3, 1),
        "a0 b1 c2 d3",
        3,
    ),
    ("é a\n界 a\n", "g/a/s//é/", "é é\n界 é\n", (1, 0), "a0 b1", 1),
    ("a\n", "g/a/s/a//", "\n", (0, 0), "a0", 0),
    (
        "1\n2\n3\n4\n5\n6\n7\n8\n",
        r"g/[27]/s/$/\r/",
        "1\n2\n\n3\n4\n5\n6\n7\n\n8\n",
        (8, 0),
        "a0 b1 c3 d4 e5 f6 g7 h9",
        7,
    ),
    ("a\na\nb\n", r"g/a/s/a/a\ra/", "a\na\na\na\nb\n", (3, 0), "a0 b2 c4", 2),
    ("é1\nb\né", "g/é/s//&!/", "é!1\nb\né!", (2, 0), "a0 b1 c2", 2),
    (
        "a.b\nc\na.b\n",
        r"g#a.b#s/\./\//",
        "a/b\nc\na/b\n",
        (2, 0),
        "a0 b1 c2",
        2,
    ),
];

#[test]
fn a_substitute_on_the_marked_lines_is_one_change_and_leaves_what_nvim_does() {
    for row in SUBSTITUTED {
        let mut vim = scene(row.0);
        assert_eq!(ex(&mut vim, row.1), 1, "{}", row.1);
        stands(&vim, row);
    }
}

const DELETED: [(Row, &str); 30] = [
    ((TEXT, "g/e/d", "two\nsix\n", (1, 0), "b0 f1", 1), "  five e"),
    (
        (
            TEXT,
            "g!/e/d",
            "one e\nthree e\nfour e\n  five e\n",
            (3, 2),
            "a0 c1 d2 e3",
            4,
        ),
        "six",
    ),
    (
        (
            TEXT,
            "v/e/d",
            "one e\nthree e\nfour e\n  five e\n",
            (3, 2),
            "a0 c1 d2 e3",
            4,
        ),
        "six",
    ),
    ((TEXT, "g/^/d", "", (0, 0), "", 0), "six"),
    (
        (
            TEXT,
            "2,4g/e/d",
            "one e\ntwo\n  five e\nsix\n",
            (2, 2),
            "a0 b1 e2 f3",
            2,
        ),
        "four e",
    ),
    ((TEXT, "g/e/d a", "two\nsix\n", (1, 0), "b0 f1", 1), "  five e"),
    (
        (TEXT, "g/e/d A", "two\nsix\n", (1, 0), "b0 f1", 1),
        "old\none e\nthree e\nfour e\n  five e",
    ),
    ((TEXT, "g/e/d _", "two\nsix\n", (1, 0), "b0 f1", 1), "old"),
    ((TEXT, "g/e/d 2", "", (0, 0), "", 0), "  five e\nsix"),
    ((TEXT, "g/e/d a 2", "", (0, 0), "", 0), "  five e\nsix"),
    ((TEXT, "g/e/d3", "", (0, 0), "", 0), "four e\n  five e\nsix"),
    ((TEXT, "g/e/d a2", "", (0, 0), "", 0), "  five e\nsix"),
    (
        (
            TEXT,
            "g/six/d 5",
            "one e\ntwo\nthree e\nfour e\n  five e\n",
            (4, 2),
            "a0 b1 c2 d3 e4",
            5,
        ),
        "six",
    ),
    ((TEXT, "g/^/d 2", "", (0, 0), "", 0), "  five e\nsix"),
    (
        (
            TEXT,
            "g/two/d 2",
            "one e\nfour e\n  five e\nsix\n",
            (1, 0),
            "a0 d1 e2 f3",
            1,
        ),
        "two\nthree e",
    ),
    ((TEXT, "g/e/delete", "two\nsix\n", (1, 0), "b0 f1", 1), "  five e"),
    (
        (
            TEXT,
            "g/six/d",
            "one e\ntwo\nthree e\nfour e\n  five e\n",
            (4, 2),
            "a0 b1 c2 d3 e4",
            5,
        ),
        "six",
    ),
    (
        (
            TEXT,
            "g/ive/d",
            "one e\ntwo\nthree e\nfour e\nsix\n",
            (4, 0),
            "a0 b1 c2 d3 f4",
            4,
        ),
        "  five e",
    ),
    (("a\nb\na", "g/a/d", "b", (0, 0), "b0", 0), "a"),
    (("a\nb\na", "g/^/d", "", (0, 0), "", 0), "a"),
    (("a\nb\na", "g/b/d", "a\na", (1, 0), "a0 c1", 1), "b"),
    (
        ("  a\n\tb x\n  c\n\td x", "g/x/d", "  a\n  c", (1, 2), "a0 c1", 1),
        "\td x",
    ),
    (
        ("  a\n\tb x\n  c\n\td x", "v/x/d", "\tb x\n\td x", (1, 1), "b0 d1", 1),
        "  c",
    ),
    (("é a\n界 a\né\n", "g/a/d", "é\n", (0, 0), "c0", 0), "界 a"),
    (("a\n", "g/a/d", "", (0, 0), "", 0), "a"),
    (
        (
            "x 1\nx 2\nx 3\nx 4\nx 5\nx 6\nx 7\nx 8\nx 9\nx 10\nx 11\nz\n",
            "g/x/d",
            "z\n",
            (0, 0),
            "",
            0,
        ),
        "x 11",
    ),
    (
        (
            "1\n2\n3\n4\n5\n6\n7\n8\n",
            "g/[27]/d",
            "1\n3\n4\n5\n6\n8\n",
            (5, 0),
            "a0 c1 d2 e3 f4 h5",
            5,
        ),
        "7",
    ),
    (("a\nx\na\n\n\na", "g/a/d", "x\n\n\n", (2, 0), "b0 d1 e2", 2), "a"),
    (("a\n\na", "g/a/d", "", (0, 0), "b0", 0), "a"),
    (("a1\nb\na2\n", "3g/a/d", "a1\nb\n", (1, 0), "a0 b1", 2), "a2"),
];

#[test]
fn a_delete_of_the_marked_lines_is_one_change_and_leaves_what_nvim_does() {
    for (row, taken) in DELETED {
        let mut vim = scene(row.0);
        assert_eq!(ex(&mut vim, row.1), 1, "{}", row.1);
        stands(&vim, row);
        assert_eq!(vim.register().unwrap().text, taken, "{}", row.1);
    }
}

/// An address counts from the line in hand, as it then stands.
#[test]
fn a_command_with_an_address_runs_line_by_line() {
    for (line, changes, want) in [
        ("g/e/+1s/$/!/", 4, "one e\ntwo!\nthree e\nfour e!\n  five e!\nsix!\n"),
        ("g/e/.,+1d", 3, ""),
        ("g/o/+1d", 2, "one e\nthree e\nfour e\nsix\n"),
    ] {
        let mut vim = scene(TEXT);
        assert_eq!(ex(&mut vim, line), changes, "{line}");
        assert_eq!(vim.text(), want, "{line}");
    }
}

/// As in Neovim, wherever the lines it changed are.
#[test]
fn undo_goes_back_to_where_the_line_was_typed() {
    for (line, at) in [
        ("g/e/s//Y/", 3),
        ("v/e/s/^/> /", 5),
        ("2,4g/e/d", 0),
        ("g/ive/d", 1),
        ("d 2", 3),
    ] {
        let mut vim = scene(TEXT);
        typed(&mut vim, &format!("{}G", at + 1));
        assert_eq!(ex(&mut vim, line), 1, "{line}");
        typed(&mut vim, "u");
        vim.loaded(TEXT.as_bytes());
        assert_eq!(vim.position().0, at, "{line}");
        for (at, name) in ('a'..='f').enumerate() {
            assert_eq!(left(&vim, name), Some(at), "{line}: {name}");
        }
    }
}

/// The registers a `:g` with `:d` fills, put after a `z`.
#[test]
fn a_delete_fills_the_registers_as_one_line_after_another_does() {
    let text = "x1\nx2\nx3\nz\nx4\nx5\nx6\nx7\nx8\nx9\nx10\nx11\n";
    for (line, put, want) in [
        ("g/x/d", "\"1p\"2p\"9p", "z\nx11\nx10\nx3\n"),
        ("g/x/d a", "\"ap\"1p", "z\nx11\nx11\n"),
        ("g/x/d _", "\"1p", "z\n"),
        (
            "g/x/d A",
            "p\"9p",
            "z\nold\nx3\nx1\nx2\nx3\nx4\nx5\nx6\nx7\nx8\nx9\nx10\nx11\n",
        ),
        (
            "g/[13]/d a2",
            "\"ap\"1p\"2p",
            "x4\nx5\nx6\nx7\nx8\nx9\nx10\nx10\nx3\nz\nx11\nx11\n",
        ),
    ] {
        let mut vim = scene(text);
        ex(&mut vim, line);
        typed(&mut vim, put);
        assert_eq!(vim.text(), want, "{line} {put}");
    }
    let mut vim = scene(text);
    ex(&mut vim, "g/x/d +");
    assert_eq!(vim.clipped().as_deref(), Some("x11\n"));
}

/// Every line marked, a second window near the end, and a jump.
fn places(text: &str) -> Vim {
    let mut vim = Vim::default();
    vim.opened(Rd(20), Some(Rd(30)), text.as_bytes(), 3, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.copy_window(Rd(1), Rd(2)).unwrap();
    vim.activate_window(Rd(2)).unwrap();
    typed(&mut vim, "Gkl");
    vim.activate_window(Rd(1)).unwrap();
    for (at, name) in ('a'..='h').take(vim.line_count()).enumerate() {
        typed(&mut vim, &format!("{}Glm{name}", at + 1));
    }
    typed(&mut vim, "GmZgg");
    vim
}

/// `command` on what `select` marks, and with an address of its own,
/// with which the lines are taken one by one.
fn both_ways(text: &str, select: &str, command: &str) {
    let (mut whole, mut single) = (places(text), places(text));
    ex(&mut whole, &format!("{select}{command}"));
    ex(&mut single, &format!("{select}.{command}"));
    let at = format!("{text:?} :{select}{command}");
    assert_eq!(whole.text(), single.text(), "{at}");
    assert_eq!(whole.position(), single.position(), "{at}");
    assert_eq!(whole.register(), single.register(), "{at}");
    assert_eq!(whole.notice().2, single.notice().2, "{at}");
    // One by one, the very last line leaves its mark behind, and takes
    // the mark of an empty line above it along.
    if whole.text().is_empty() || text.ends_with("\n\nax") {
        return;
    }
    assert_eq!(whole.marks(), single.marks(), "{at}");
    assert_eq!(whole.jumps().1, single.jumps().1, "{at}");
    let [there, one] = [&whole, &single].map(|vim| {
        let view = vim.window_view(Rd(2)).unwrap();
        (view.top, view.cursor)
    });
    assert_eq!(there, one, "{at}");
}

#[test]
fn every_place_stands_where_the_lines_one_by_one_leave_it() {
    let texts = [
        "ax\nb\nax\nax\n\nc\nax\n",
        "ax\nb\nax",
        "\nax\n\nax",
        "ax\n\nax",
        "b\nax\nax\nc\nd\nax\ne\nax\nf",
        "ax\nax\n",
        "x\n\n\n",
    ];
    let commands = [
        "d",
        "d 2",
        "d 3",
        "d a",
        "s/a/b/",
        "s/a/\\r/",
        "s/x/\\r\\r&/",
        "s/a//",
        "s/none/y/",
    ];
    for (text, command) in
        texts.iter().flat_map(|text| commands.map(|c| (text, c)))
    {
        for select in ["g/x/", "v/x/", "2,$g/x/"] {
            both_ways(text, select, command);
        }
    }
}

/// `<C-v>` with `I` is the other change made on many lines at once.
#[test]
fn a_block_insert_reaches_each_line_long_enough_and_keeps_the_marks() {
    let mut vim = scene("abc\nd\nefg\n\néhi\njkl");
    let made = typed(&mut vim, "gg0ll<C-v>GIxy<Esc>");
    assert_eq!(vim.text(), "abxyc\nd\nefxyg\n\néhxyi\njkxyl");
    let Effect::Edits(edits) = made else { panic!() };
    assert!(vim.whole(&edits).is_some());
    assert_eq!(vim.position(), (0, 2));
    assert_eq!(left(&vim, 'f'), Some(5));
}

#[test]
fn a_miss_is_silent_and_ends_on_the_last_marked_line() {
    let mut vim = scene(TEXT);
    assert_eq!(ex(&mut vim, "g/e/s/zzz/y/"), 0);
    assert_eq!((vim.position(), vim.notice().2), ((4, 0), ""));
    assert!(!vim.rung());
}

#[test]
fn a_folded_text_keeps_the_folds_between_the_lines_deleted() {
    let source = "o\none {{{\n1\nx }}}\no\ntwo {{{\n2\nx }}}\no\n";
    let mut vim = Vim::default();
    vim.opened(Rd(20), None, source.as_bytes(), 20, 0, None);
    vim.bind_window(Rd(1)).unwrap();
    vim.set("foldmethod=marker foldlevel=0");
    typed(&mut vim, "jzo");
    ex(&mut vim, "g/^o$/d");
    assert_eq!(vim.text(), "one {{{\n1\nx }}}\ntwo {{{\n2\nx }}}\n");
    let folds = vim.window_folds(Rd(1)).unwrap().1;
    let lines: Vec<u64> = folds.iter().map(|fold| fold.line).collect();
    assert_eq!(lines, [3], "one stays open and two closed");
}

/// As in Neovim, and as the lines one by one leave it: past the end is
/// the closed fold the last line is in, if its first line is there.
#[test]
fn a_delete_down_to_a_closed_fold_ends_on_its_first_line() {
    for (text, line) in [
        ("a\nb{{{\nc\nd}}}\nx\nx\n", 1),
        ("x\na\nb{{{\nc\nd}}}\nx\nx", 1),
        ("x\na\nb{{{\nx\nc\nd}}}\nx\n", 1),
        ("a\nx{{{\nb\nc}}}\nx\n", 2),
        ("a\nb{{{\nc\nx}}}\n", 1),
        ("a\nx{{{\nb{{{\nc}}}\nd}}}\nx\n", 3),
        ("x\nb{{{\nc\nd}}}\n", 0),
        // A fold's end goes with a line, and so does the start of one.
        ("a{{{\nb\nx}}}\nc{{{\nd\ne}}}\nx\n", 0),
        ("a{{{\nx{{{\nb}}}}}}\nc\nx\n", 2),
    ] {
        for command in ["g/x/d", "g/x/.d"] {
            let mut vim = scene(text);
            vim.set("foldmethod=marker foldlevel=0");
            ex(&mut vim, command);
            assert_eq!(vim.position(), (line, 0), "{text:?} :{command}");
        }
    }
}

/// The fold's marker goes with its line, so the cursor is in no fold.
#[test]
fn the_wanted_column_is_of_the_folds_a_delete_leaves() {
    let mut vim = scene("x{{{\n  c\nlong\n");
    vim.set("foldmethod=marker foldlevel=0");
    ex(&mut vim, "g/x/d");
    assert_eq!(vim.position(), (0, 2));
    typed(&mut vim, "j");
    assert_eq!(vim.position(), (1, 2));
}

#[test]
fn a_count_of_a_delete_reads_as_nvim_reads_it() {
    for (arg, said) in [
        ("0", "E939: Positive count required"),
        ("2 3", "E488: Trailing characters"),
        ("x y", "E488: Trailing characters"),
        ("a0", "E939: Positive count required"),
    ] {
        let mut vim = scene(TEXT);
        assert_eq!(ex(&mut vim, &format!("d {arg}")), 0, "{arg}");
        assert_eq!(vim.notice().2, said, "{arg}");
        assert_eq!(vim.text(), TEXT, "{arg}");
    }
    let mut vim = scene(TEXT);
    ex(&mut vim, "5d 99999999999999999999999");
    assert_eq!(vim.text(), "one e\ntwo\nthree e\nfour e\n");
}

/// With no line to delete there is no change: redo stays, and so does
/// the register.
#[test]
fn a_delete_on_an_empty_text_is_no_change() {
    for line in ["g/^/d", "v/x/d", "g/^/d 3"] {
        let mut vim = common::on("");
        typed(&mut vim, "ia<Esc>u");
        vim.loaded(b"");
        ex(&mut vim, line);
        assert!(vim.register().is_none(), "{line}");
        assert_eq!(typed(&mut vim, "<C-r>"), Effect::Redo, "{line}");
    }
}

/// A jump on a deleted line goes to the line that takes its place, as in
/// Neovim.
#[test]
fn a_delete_of_marked_lines_moves_their_jumps() {
    let mut vim = common::on("a\nx\nb\nx\nc\n");
    typed(&mut vim, "2G4G5G1G");
    ex(&mut vim, "g/x/d");
    let lines: Vec<_> = vim.jumps().1.iter().map(|at| at.0.line).collect();
    assert_eq!(lines, [1, 2, 2, 0]);
}

/// `j` after it keeps to the column the cursor was put in.
#[test]
fn a_delete_of_marked_lines_sets_the_wanted_column() {
    let mut vim = common::on("x\n  one line\n  another line\n");
    typed(&mut vim, "gg$");
    ex(&mut vim, "g/x/d");
    assert_eq!(vim.position(), (0, 2));
    typed(&mut vim, "j");
    assert_eq!(vim.position(), (1, 2));
}
