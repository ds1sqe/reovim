//! A count before an insert or a put, with the results of Neovim.
mod common;

use common::{Vim, edits, typed};
use reovim_client_api::pairs::PairDecision;
use reovim_plugin_vim::{BUDGET, Effect, Mode};

const TEXT: &str = "ab cd ef\nij kl\nmn\n";

/// The keys, what they leave of the text, and where the cursor is.
type Row = (&'static str, &'static str, (usize, usize));

fn leaves(text: &str, rows: &[Row]) {
    for (keys, want, at) in rows {
        let mut vim = Vim::default();
        vim.loaded(text.as_bytes());
        vim.set("ts=8 sw=8");
        typed(&mut vim, keys);
        assert_eq!(vim.text(), *want, "{keys}");
        assert_eq!(vim.position(), *at, "{keys}");
        assert_eq!(vim.mode(), Mode::Normal, "{keys}");
    }
}

#[test]
fn a_count_before_an_insert_types_its_text_again() {
    let rows: &[Row] = &[
        ("3ix<Esc>", "xxxab cd ef\nij kl\nmn\n", (0, 2)),
        ("3axy<Esc>", "axyxyxyb cd ef\nij kl\nmn\n", (0, 6)),
        ("j3Ix<Esc>", "ab cd ef\nxxxij kl\nmn\n", (1, 2)),
        ("3Ax<Esc>", "ab cd efxxx\nij kl\nmn\n", (0, 10)),
        ("3ox<Esc>", "ab cd ef\nx\nx\nx\nij kl\nmn\n", (3, 0)),
        ("3Ox<Esc>", "x\nx\nx\nab cd ef\nij kl\nmn\n", (2, 0)),
        ("3o<Esc>", "ab cd ef\n\n\n\nij kl\nmn\n", (3, 0)),
        ("3Rxy<Esc>", "xyxyxyef\nij kl\nmn\n", (0, 5)),
        ("3ix<CR>y<Esc>", "x\nyx\nyx\nyab cd ef\nij kl\nmn\n", (3, 0)),
        ("3ox<CR>y<Esc>", "ab cd ef\nx\ny\nx\ny\nx\ny\nij kl\nmn\n", (6, 0)),
        ("3i\u{e9}\u{754c}<Esc>", "é界é界é界ab cd ef\nij kl\nmn\n", (0, 5)),
        // As typed, not as it came out: this takes `ef` and more.
        ("3A<BS>x<Esc>", "ab cd ex\nij kl\nmn\n", (0, 7)),
        ("3A<BS><BS><Esc>", "ab\nij kl\nmn\n", (0, 1)),
        // A Backspace that took nothing is not typed again.
        ("3i<BS>x<Esc>", "xxxab cd ef\nij kl\nmn\n", (0, 2)),
        ("<C-v>j3Ix<Esc>", "xxxab cd ef\nxxxij kl\nmn\n", (0, 0)),
        ("<C-v>jl3Ax<Esc>", "abxxx cd ef\nijxxx kl\nmn\n", (0, 0)),
        // The count of `c` is its motion's.
        ("c2wx<Esc>", "x ef\nij kl\nmn\n", (0, 0)),
        ("2ix<Esc>jccy<Esc>", "xxab cd ef\ny\nmn\n", (1, 0)),
    ];
    leaves(TEXT, rows);
    // Each line is as deep as the one above it.
    leaves(
        "\tab\n",
        &[
            ("3ox<Esc>", "\tab\n\tx\n\tx\n\tx\n", (3, 1)),
            ("3o<Tab>x<Esc>", "\tab\n\t\tx\n\t\t\tx\n\t\t\t\tx\n", (3, 4)),
            ("3o<Esc>", "\tab\n\n\n\n", (3, 0)),
            ("3o<BS>x<Esc>", "\tab\nxxx\n", (1, 2)),
        ],
    );
}

#[test]
fn an_arrow_key_ends_the_count_when_it_moves() {
    leaves(
        TEXT,
        &[
            ("3ix<Left>y<Esc>", "yxab cd ef\nij kl\nmn\n", (0, 0)),
            ("3ix<Down>y<Esc>", "xab cd ef\niyj kl\nmn\n", (1, 1)),
            ("3ix<End>y<Esc>", "xab cd efy\nij kl\nmn\n", (0, 9)),
            ("3Ax<End>y<Esc>", "ab cd efxy\nij kl\nmn\n", (0, 9)),
            ("3i<Home>x<Esc>", "xab cd ef\nij kl\nmn\n", (0, 0)),
            ("3Ax<Right>y<Esc>", "ab cd efxyxyxy\nij kl\nmn\n", (0, 13)),
            ("3ix<Up><Esc>", "xxxab cd ef\nij kl\nmn\n", (0, 2)),
            ("3Rx<Left>y<Esc>", "yb cd ef\nij kl\nmn\n", (0, 0)),
        ],
    );
}

#[test]
fn a_counted_insert_is_repeated_with_its_count_or_another() {
    leaves(
        TEXT,
        &[
            ("3ix<Esc>j.", "xxxab cd ef\nijxxx kl\nmn\n", (1, 4)),
            ("3ix<Esc>j2.", "xxxab cd ef\nijxx kl\nmn\n", (1, 3)),
            ("ix<Esc>j3.", "xab cd ef\nxxxij kl\nmn\n", (1, 2)),
        ],
    );
}

#[test]
fn a_counted_insert_left_for_another_window_is_whole() {
    for keys in ["3ix", "3Rx"] {
        let mut vim = Vim::default();
        vim.loaded(b"abcd\n");
        typed(&mut vim, keys);
        vim.finish_window();
        assert!(vim.text().starts_with("xxx"), "{keys}");
        assert_eq!(vim.mode(), Mode::Normal, "{keys}");
    }
}

/// All a count types is of the insert it is before.
#[test]
fn a_counted_insert_is_one_step_of_undo() {
    for keys in ["3ix<Esc>", "3o<Esc>", "3Rx<Esc>"] {
        let mut vim = Vim::default();
        vim.loaded(TEXT.as_bytes());
        let Effect::Edits(edits) = typed(&mut vim, keys) else {
            panic!("{keys}")
        };
        assert_eq!(edits.len(), 1, "{keys}");
        assert!(edits[0].join, "{keys}");
    }
}

/// The rows of a block and the counted text on its first are one batch,
/// so a tall block takes one pass.
#[test]
fn a_counted_insert_of_a_block_is_one_batch() {
    let text = "abc\nd\nefg\nhij\n";
    for (keys, want) in [
        ("l<C-v>jjj3Ix<Esc>", "axxxbc\ndxxx\nexxxfg\nhxxxij\n"),
        ("<C-v>jjj2Axy<Esc>", "axyxybc\ndxyxy\nexyxyfg\nhxyxyij\n"),
    ] {
        let mut vim = Vim::default();
        vim.loaded(text.as_bytes());
        let Effect::Edits(edits) = typed(&mut vim, keys) else {
            panic!("{keys}")
        };
        assert_eq!(vim.text(), want, "{keys}");
        assert!(vim.whole(&edits).is_some(), "{keys}");
        typed(&mut vim, "`[");
        let first = vim.position();
        typed(&mut vim, "`]");
        assert_eq!((first.0, vim.position().0), (0, 3), "{keys}");
    }
}

#[test]
fn a_count_past_the_budget_leaves_the_text_typed_once() {
    for (count, text) in [
        (BUDGET, "x".repeat(BUDGET) + TEXT),
        (BUDGET + 1, String::from("x") + TEXT),
        (usize::MAX, String::from("x") + TEXT),
    ] {
        let mut vim = Vim::default();
        vim.loaded(TEXT.as_bytes());
        typed(&mut vim, &format!("{count}ix<Esc>"));
        assert!(vim.text() == text, "{count}");
        assert_eq!(
            vim.notice().2.contains("exceeds replay budget"),
            count > BUDGET
        );
        assert_eq!(vim.mode(), Mode::Normal);
    }
}

/// The edits already made reach the Buffer: a dropped indent, a block's
/// other rows.
#[test]
fn a_refused_count_hands_over_every_edit() {
    let text = "    abc def\n    next one\n    last\n";
    for (keys, row) in [
        ("60000oab<CR><Esc>", "ab\n\n    next one"),
        ("60000oab<CR><Esc>j.", "next one\n    ab\n\n    last"),
        ("60000Oab<CR><Esc>", "    ab\n\n    abc"),
        ("60000Aab<CR><Esc>", "defab\n\n    next"),
        ("60000o<Tab><CR><Esc>", "def\n    \t\n\n    next"),
        ("100001o<Esc>", "def\n\n    next"),
        ("60000iab<Esc>", "ab    abc"),
        ("$60000Rxy<CR><Esc>", "dexy\n\n    next"),
        ("<C-v>jj60000Iab<Esc>", "ab    last"),
        ("<C-v>jj60000Aab<Esc>", " ab   last"),
    ] {
        let mut vim = Vim::default();
        vim.loaded(text.as_bytes());
        let mut buffer = text.to_string();
        for edit in edits(&mut vim, keys) {
            let at = usize::try_from(edit.at).unwrap();
            let end = at + usize::try_from(edit.len).unwrap();
            buffer.replace_range(at..end, &edit.text);
        }
        assert_eq!(vim.text(), buffer, "{keys}");
        assert!(buffer.contains(row), "{keys} {buffer:?}");
        let what = if keys.contains("0R") { "Replace" } else { "Insert" };
        let said = format!("E: {what} count exceeds replay budget");
        assert_eq!(vim.status(), said, "{keys}");
    }
}

#[test]
fn a_put_with_g_leaves_the_cursor_after_what_it_put() {
    leaves(
        TEXT,
        &[
            ("yygp", "ab cd ef\nab cd ef\nij kl\nmn\n", (2, 0)),
            ("yy2gp", "ab cd ef\nab cd ef\nab cd ef\nij kl\nmn\n", (3, 0)),
            ("yy2gP", "ab cd ef\nab cd ef\nab cd ef\nij kl\nmn\n", (2, 0)),
            ("yyG2gp", "ab cd ef\nij kl\nmn\nab cd ef\nab cd ef\n", (4, 0)),
            ("yiw3gp", "aabababb cd ef\nij kl\nmn\n", (0, 7)),
            ("yiw3gP", "abababab cd ef\nij kl\nmn\n", (0, 6)),
            ("yiwG$3gp", "ab cd ef\nij kl\nmnababab\n", (2, 7)),
            ("<C-v>jy3gp", "aaaab cd ef\niiiij kl\nmn\n", (1, 4)),
            (
                "yy2gp.",
                concat!(
                    "ab cd ef\nab cd ef\nab cd ef\nij kl\n",
                    "ab cd ef\nab cd ef\nmn\n"
                ),
                (6, 0),
            ),
            ("<C-v>jyG2gp", "ab cd ef\nij kl\nmaan\n ii\n", (3, 2)),
            ("v$yG$gp", "ab cd ef\nij kl\nmnab cd ef\n\n", (3, 0)),
            ("yiwdgpx", "b cd ef\nij kl\nmn\n", (0, 0)),
        ],
    );
}

/// The provider's answer to one key.
fn decided(at: u64, text: &str, cursor: u64) -> PairDecision {
    PairDecision {
        generation: 0,
        active: true,
        handled: true,
        edit: !text.is_empty(),
        at,
        len: 0,
        text: text.into(),
        cursor,
    }
}

/// The other half of a bracket is typed again as it was answered, and
/// so is the step over one.
#[test]
fn a_counted_insert_with_pairs_on_types_whole_pairs_again() {
    for (closed, want, at) in
        [(false, "((()))\n", (0, 2)), (true, "(x)(x)(x)\n", (0, 8))]
    {
        let mut vim = Vim::default();
        vim.loaded(b"\n");
        vim.pairing(true);
        typed(&mut vim, "3i");
        assert_eq!(typed(&mut vim, "("), Effect::Pair('('));
        vim.pair_scalar('(');
        vim.pair_decision(decided(1, ")", 1)).unwrap();
        if closed {
            assert_eq!(typed(&mut vim, "x"), Effect::Pair('x'));
            vim.pair_scalar('x');
            assert_eq!(typed(&mut vim, ")"), Effect::Pair(')'));
            vim.pair_decision(decided(2, "", 3)).unwrap();
        }
        typed(&mut vim, "<Esc>");
        assert_eq!((vim.text(), vim.position()), (want, at));
    }
}

/// Types `c` before a `)`, answered as the provider does: the new
/// bracket goes after the one that is there.
fn answered(vim: &mut Vim, c: char) {
    assert_eq!(typed(vim, &c.to_string()), Effect::Pair(c));
    let here = vim.insertion_cursor() as u64;
    if c != ')' {
        vim.pair_scalar(c);
    }
    let reply = match c {
        '(' => decided(here + 2, ")", here + 1),
        ')' => decided(here, "", here + 1),
        _ => return,
    };
    vim.pair_decision(reply).unwrap();
}

/// A closing bracket already there is not taken for the new one.
#[test]
fn a_counted_insert_before_a_bracket_types_whole_pairs_again() {
    for (typing, want, at) in [
        ("(", "f(a((()))) + b\n", (0, 5)),
        ("()", "f(a()()()) + b\n", (0, 8)),
        ("(x)", "f(a(x)(x)(x)) + b\n", (0, 11)),
    ] {
        let mut vim = Vim::default();
        vim.loaded(b"f(a) + b\n");
        vim.pairing(true);
        typed(&mut vim, "f)3i");
        for c in typing.chars() {
            answered(&mut vim, c);
        }
        typed(&mut vim, "<Esc>");
        assert_eq!((vim.text(), vim.position()), (want, at), "{typing}");
    }
}

/// An answer that shares its first bytes with the text there begins
/// after them, as a tag's end does.
#[test]
fn a_counted_insert_repeats_an_answer_further_on() {
    let mut vim = Vim::default();
    vim.loaded(b"</p>\n");
    vim.pairing(true);
    typed(&mut vim, "3i");
    typed(&mut vim, ">");
    vim.pair_scalar('>');
    vim.pair_decision(decided(3, "b></", 1)).unwrap();
    assert_eq!(vim.text(), "></b></p>\n");
    typed(&mut vim, "<Esc>");
    assert_eq!(vim.text(), ">>></b></b></b></p>\n");
}
