//! The indent Enter, `o` and `cc` copy goes with the insert that copied
//! it: `i<Esc>` after any insert changes nothing. Every row is what
//! Neovim 0.13.0 leaves, the cursor's line and column with it.
mod common;

use common::{Vim, on, typed};
use reovim_client_api::pairs::PairDecision;
use reovim_plugin_vim::{Effect, Mode};

/// `keys` on `text` leave `after` and the cursor one place right of
/// `position`; `i<Esc>` then only steps back onto it.
fn check(rows: &[(&str, &str, &str, (usize, usize))]) {
    for &(text, keys, after, position) in rows {
        let mut vim = on(text);
        typed(&mut vim, &format!("0{keys}i<Esc>"));
        assert_eq!(vim.text(), after, "{text:?} {keys}");
        assert_eq!(vim.position(), position, "{text:?} {keys}");
    }
}

#[test]
fn a_block_insert_ends_its_indent() {
    let two = "  hello\n  world\n";
    check(&[
        ("  hello\n", "3l<C-v>A<CR><Esc>", "  he\n  llo\n", (1, 0)),
        ("  hello\n", "$<C-v>A<CR><Esc>", "  hello\n\n", (1, 0)),
        ("  hello\n", "$<C-v>A<CR><CR><Esc>", "  hello\n\n\n", (2, 0)),
        ("  hello\n", "$<C-v>Ax<CR>y<Esc>", "  hellox\n  y\n", (1, 1)),
        ("  hello\n", "2l<C-v>I<CR><Esc>", "  \n  hello\n", (1, 0)),
        ("  hello\n", "2l<C-v>lc<CR><Esc>", "  \n  llo\n", (1, 0)),
        ("  hello\n", "$<C-v>s<CR><Esc>", "  hell\n\n", (1, 0)),
        ("\t界\n", "l<C-v>A<CR><Esc>", "\t界\n\n", (1, 0)),
        ("ab\n", "<C-v>A<CR><Esc>", "a\nb\n", (1, 0)),
        (two, "3l<C-v>jA<CR><Esc>", "  he\n  llo\n  world\n", (1, 0)),
        (two, "3l<C-v>joA<CR><Esc>", "  he\n  llo\n  world\n", (1, 0)),
        (two, "3l<C-v>j$A<CR><Esc>", "  hello\n\n  world\n", (1, 0)),
        (two, "3l<C-v>jI<CR><Esc>", "  h\n  ello\n  world\n", (1, 0)),
        (two, "3l<C-v>jc<CR><Esc>", "  h\n  llo\n  wrld\n", (1, 0)),
        (two, "3l2<C-v>A<CR><Esc>", "  hel\n  lo\n  world\n", (1, 0)),
        (two, "3l<C-v>A<CR><Esc>j03l.", "  he\n  llo\n  wo\n  rld\n", (3, 0)),
    ]);
}

/// Nothing is copied to the other rows, and the cursor stays.
#[test]
fn a_block_insert_can_end_away_from_its_text() {
    let two = "  hello\n  world\n";
    check(&[
        (two, "3l<C-v>jAx<Down><Esc>", "  hexllo\n  world\n", (1, 3)),
        (two, "3l<C-v>jA<BS><Esc>", "  hllo\n  world\n", (0, 1)),
        (two, "3l<C-v>jI<BS><Esc>", "  ello\n  world\n", (0, 0)),
        (two, "3l<C-v>jlc<BS><Esc>", "  lo\n  wld\n", (0, 0)),
        (two, "j03l<C-v>Ax<Up><Esc>", "  hello\n  woxrld\n", (0, 3)),
    ]);
}

#[test]
fn an_indent_goes_only_where_no_text_follows() {
    let text = "  foo bar\n";
    check(&[
        (text, "fbi<CR><Esc>", "  foo \n  bar\n", (1, 0)),
        (text, "fbi<CR><CR><Esc>", "  foo \n\n  bar\n", (2, 0)),
        (text, "fbR<CR><Esc>", "  foo \n  bar\n", (1, 0)),
        (text, "li<CR><Esc>", " \n foo bar\n", (1, 0)),
        ("\t\tfoo\n", "li<CR><Esc>", "\t\n\tfoo\n", (1, 0)),
        ("  foo", "A<CR><Esc>", "  foo\n\n", (1, 0)),
        (text, "A<CR><Esc>", "  foo bar\n\n", (1, 0)),
        (text, "o<Esc>", "  foo bar\n\n", (1, 0)),
        (text, "O<Esc>", "\n  foo bar\n", (0, 0)),
        (text, "cc<Esc>", "\n", (0, 0)),
    ]);
}

/// `keys` leave an indent pending, `outside` runs, and then `<Esc>`
/// leaves `after`.
fn outside(
    (text, keys): (&str, &str),
    outside: impl FnOnce(&mut Vim),
    after: &str,
) {
    let mut vim = on(text);
    typed(&mut vim, keys);
    outside(&mut vim);
    typed(&mut vim, "<Esc>");
    assert_eq!(vim.text(), after, "{text:?} {keys}");
    assert_eq!(vim.mode(), Mode::Normal);
}

#[test]
fn a_change_from_outside_ends_the_indent() {
    let enter = ("ab\n    cd\n", "GA<CR>");
    // Another Client's text, the cursor on other bytes of it.
    let peer = |text: &'static str| {
        move |vim: &mut Vim| {
            vim.loaded(text.as_bytes());
        }
    };
    outside(
        enter,
        peer("abcdefghij\nabcdefghij\n"),
        "abcdefghij\nabcdefghij\n",
    );
    outside(enter, peer("é\n"), "é\n");
    // As many bytes before the cursor, but text; blanks, but more.
    outside(enter, peer("abcdefghi\nabcd\nz\n"), "abcdefghi\nabcd\nz\n");
    outside(enter, peer("abcdefg\n      \nz\n"), "abcdefg\n      \nz\n");
    outside(enter, peer(""), "");
    // A command moves the cursor.
    let to = |place: &'static str| {
        move |vim: &mut Vim| {
            vim.ran(|vim| vim.goto(place));
        }
    };
    outside(enter, to("1"), "ab\n    cd\n    \n");
    outside(enter, to("2:5"), "ab\n    cd\n    \n");
    outside(enter, to("2:7"), "ab\n    cd\n    \n");
}

#[test]
fn a_closing_bracket_stepped_over_ends_the_indent() {
    let stepped = |vim: &mut Vim| {
        let cursor = vim.insertion_cursor() as u64 + 1;
        let reply = PairDecision {
            generation: 0,
            active: true,
            handled: true,
            edit: false,
            at: 0,
            len: 0,
            text: String::new(),
            cursor,
        };
        vim.pair_decision(reply).unwrap();
    };
    outside(("  {}\n", "$i<CR>"), stepped, "  {\n  }\n");
}

#[test]
fn backspace_in_replace_ends_the_indent() {
    let mut vim = on("  foo bar\n");
    typed(&mut vim, "0fbR<CR><BS><Esc>");
    assert_eq!(vim.text(), "  foo \n  bar\n");
}

/// A selection made from outside is a way out of an insert too.
#[test]
fn a_new_insert_starts_with_no_indent() {
    let mut vim = on("    \n  a\n");
    typed(&mut vim, "GA<CR>");
    vim.ran(|vim| vim.goto("1-1"));
    typed(&mut vim, "<Esc>gg02li<Esc>");
    assert_eq!(vim.text(), "    \n  a\n  \n");
}

#[test]
fn a_new_insert_is_not_copied_to_the_rows_of_the_last() {
    let mut vim = on("abc\nabc\nabc\n");
    typed(&mut vim, "gg0<C-v>jAx");
    vim.ran(|vim| vim.goto("3-3"));
    typed(&mut vim, "<Esc>gg0ivwyz<Esc>");
    assert_eq!(vim.text(), "vwyzaxbc\nabc\nabc\n");
}

/// The repeat is refused; the indent that goes still goes to the Buffer.
#[test]
fn a_replace_over_the_budget_sends_the_indent_it_drops() {
    let mut vim = on("    abc\nnext\n");
    let typing = "q".repeat(251);
    typed(&mut vim, &format!("$9999999999R{typing}<CR>"));
    let indent = vim.text().find("    \n").unwrap();
    let effect = typed(&mut vim, "<Esc>");
    let Effect::Edits(sent) = effect else { panic!("{effect:?}") };
    let sent: Vec<_> =
        sent.iter().map(|e| (e.at, e.len, e.text.as_str())).collect();
    assert_eq!(sent, [(indent as u64, 4, "")]);
    assert_eq!(vim.text(), format!("    ab{typing}\n\nnext\n"));
    let said = "E: count too large: the change is over 15 MiB";
    assert_eq!(vim.status(), said);
}
