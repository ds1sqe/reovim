//! A change that puts in more text than one state takes: it is made
//! whole or not at all, and leaves everything as it was.

mod common;

use common::{Vim, fed, on, tapped, typed};
use reovim_client_api::{reply, resolver::Reply};
use reovim_plugin_vim::{CHANGE, Edit, Effect, Key, Mode, cuts, edited};

const SAID: &str = "E: the change is over 15 MiB";
const ROW: usize = 64 * 1024;

/// Lines of one width, more than one change can rewrite even with the
/// widest stretches between its edits left out.
fn rows() -> String {
    let row = format!("ab o {}\n", "x".repeat(ROW - 6));
    row.repeat(CHANGE / ROW + 300)
}

type Kept = (Vec<String>, String, (usize, usize), Mode, String);

/// All a refused change must leave: registers, marks, the cursor, the
/// mode, and no key half typed. Not the jumps, for `G` in `gUG` is one.
fn kept(vim: &Vim) -> Kept {
    let names = ('0'..='9').chain('a'..='c').chain(['"', '-']);
    let mut marks = vim.marks();
    marks.retain(|mark| mark.0 != '\'');
    (
        names.map(|name| vim.stored(name)).collect(),
        format!("{marks:?}"),
        vim.position(),
        vim.mode(),
        vim.showcmd(),
    )
}

/// Over a text one line too long, what `select` selects and `keys` then
/// ask for.
fn refused(select: &str, keys: &str) {
    let mut vim = on(&rows());
    typed(&mut vim, "ylma\"byyjxgg");
    let text = vim.text().to_string();
    // Leaving Visual sets `<` and `>`, as every operator does.
    typed(&mut vim, &format!("{select}<Esc>"));
    let stood = kept(&vim);
    typed(&mut vim, &format!("gg{select}{keys}"));
    assert_eq!(vim.notice().2, SAID, "{keys}");
    assert!(vim.text() == text, "{keys}: the text");
    assert_eq!(kept(&vim), stood, "{keys}");
    typed(&mut vim, "gg.");
    assert!(*vim.text() == text[1..], "{keys}: `.` is the change before");
    assert_eq!(typed(&mut vim, "u"), Effect::Undo);
    vim.loaded(text.as_bytes());
    assert_eq!(vim.position(), (0, 0), "{keys}: undo is of `.`");
}

#[test]
fn a_change_too_large_leaves_everything_as_it_was() {
    refused("", "gUG");
    refused("", ">G");
    refused("", "\"b300p");
}

#[test]
fn a_selection_too_large_to_change_keeps_its_registers() {
    refused("<C-v>G", "d");
    refused("<C-v>G", "c");
    refused("<C-v>G", "p");
}

#[test]
fn a_range_too_large_to_substitute_changes_no_line() {
    let mut vim = on(&rows());
    let text = vim.text().to_string();
    typed(&mut vim, "yljmaj");
    let stood = kept(&vim);
    let last = vim.line_count() - 1;
    assert_eq!(vim.ran(|vim| vim.substitute((0, last), "o/O/")), Effect::Moved);
    assert_eq!(vim.notice().2, SAID);
    assert!(vim.text() == text, "the text");
    assert_eq!(kept(&vim), stood);
    // Few enough lines of the same text fit.
    let made = vim.ran(|vim| vim.substitute((0, 300), "o/O/"));
    assert!(matches!(made, Effect::Edits(edits) if edits.len() == 301));
}

/// One line of `CHANGE` bytes is the most one operator puts in.
#[test]
fn one_edit_is_taken_at_the_limit_and_refused_a_byte_past_it() {
    for (extra, fits) in [(0, true), (1, false)] {
        let text = format!("{}\n", "a".repeat(CHANGE + extra));
        let mut vim = on(&text);
        let made = typed(&mut vim, "gUU");
        assert_eq!(matches!(made, Effect::Edits(_)), fits, "{extra}");
        let want = if fits { text.to_uppercase() } else { text };
        assert!(vim.text() == want, "{extra}");
        assert_eq!(vim.notice().2, if fits { "" } else { SAID });
    }
}

/// Lines the same width apart, `short` bytes missing from the last.
fn apart(lines: usize, short: usize) -> Vec<Edit> {
    let at = |line| line * ROW - usize::from(line + 1 == lines) * short;
    let edit = |line| edited(at(line), 1, "O".into(), line > 0);
    (0..lines).rev().map(edit).collect()
}

#[test]
fn a_batch_is_taken_at_the_limit_and_refused_a_byte_past_it() {
    // 225 of the stretches between the lines are left out.
    let size = |lines: usize| lines + (lines - 226) * (ROW - 1);
    let lines = (227..1000).find(|&lines| size(lines) > CHANGE);
    let lines = lines.unwrap();
    let over = size(lines) - CHANGE;
    let left = cuts(&apart(lines, over)).unwrap();
    assert_eq!(left.len(), 225);
    assert!(left.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(cuts(&apart(lines, over - 1)), None);
    // The widest are the ones left out, wherever they are.
    let wide = [CHANGE * 3, CHANGE + 2, CHANGE + 1, 0]
        .map(|at| edited(at, 1, "O".into(), true));
    assert_eq!(cuts(&wide), Some(vec![1, 2, 3]));
}

/// `"+p`, the clipboard holding `text`.
fn pasted(vim: &mut Vim, text: String) {
    let Effect::Clipboard(continuation) = typed(vim, "\"+p") else {
        panic!("no ask")
    };
    let kind = reply::PASTED;
    vim.reply(&Reply { continuation, kind, text, error: 0 });
}

#[test]
fn a_clipboard_too_large_to_put_leaves_the_change_before() {
    let mut vim = on("abc\n");
    typed(&mut vim, "x");
    pasted(&mut vim, "y".repeat(CHANGE + 1));
    assert_eq!((vim.text(), vim.notice().2), ("bc\n", SAID));
    typed(&mut vim, ".");
    assert_eq!(vim.text(), "c\n");
    // A put that fits is itself what `.` repeats after a refused one.
    pasted(&mut vim, "z".into());
    assert_eq!(vim.text(), "cz\n");
    typed(&mut vim, &format!("{}p", CHANGE + 1));
    assert_eq!((vim.text(), vim.notice().2), ("cz\n", SAID));
    let put = ['"', '+', 'p'].map(Key::Char);
    assert_eq!(vim.key(tapped(Key::Char('.'))), fed(&put, true));
}

/// No insert over the lines of the block waits for the next Escape.
#[test]
fn a_block_refused_is_forgotten() {
    let mut vim = on(&rows());
    typed(&mut vim, "<C-v>Gc");
    assert_eq!((vim.mode(), vim.notice().2), (Mode::Normal, SAID));
    let len = vim.text().len();
    typed(&mut vim, "ggiz<Esc>");
    assert_eq!((vim.text().len(), vim.position()), (len + 1, (0, 0)));
}

/// The next key makes a change, and undoing it goes back to the cursor.
fn undoes(vim: &mut Vim) {
    let text = vim.text().to_string();
    assert_eq!((vim.position(), vim.notice().2), ((2, 2), SAID));
    typed(vim, "xgg");
    assert!(vim.text() != text, "changed");
    assert_eq!(typed(vim, "u"), Effect::Undo);
    vim.loaded(text.as_bytes());
    assert_eq!(vim.position(), (2, 2));
}

#[test]
fn a_change_refused_leaves_no_place_for_a_later_undo() {
    let mut vim = on(&format!("abcd\n\nabod\n{}", rows()));
    let last = vim.line_count() - 1;
    typed(&mut vim, "3gg$h");
    vim.ran(|vim| vim.substitute((2, last), "o/O/"));
    undoes(&mut vim);
    typed(&mut vim, "$vh");
    pasted(&mut vim, "y".repeat(CHANGE + 1));
    undoes(&mut vim);
}

#[test]
fn an_indent_too_large_to_keep_stays_as_text() {
    let text = format!("{}x\n", " ".repeat(CHANGE + 1));
    let mut vim = on(&text);
    typed(&mut vim, "cc");
    assert_eq!((vim.mode(), vim.notice().2), (Mode::Normal, SAID));
    typed(&mut vim, "i<Esc>");
    assert!(vim.text() == text, "kept");
}

#[test]
fn a_selection_past_the_line_refused_leaves_the_cursor_on_it() {
    let mut vim = on(&format!("{}\n", "a".repeat(CHANGE + 1)));
    typed(&mut vim, "v$U");
    assert_eq!((vim.position(), vim.notice().2), ((0, CHANGE), SAID));
}

/// The `c` alone fits, and 40 letters on each of its rows do not.
#[test]
fn a_block_change_refused_at_escape_gives_back_what_it_took() {
    let text = format!("ab o {}\n", "x".repeat(9_594)).repeat(1_864);
    let mut vim = on(&text);
    typed(&mut vim, "ylma\"byyl<C-v>G<Esc>");
    let stood = kept(&vim);
    typed(&mut vim, "1gg0l<C-v>Gc");
    assert!(kept(&vim).0 != stood.0, "a `c` that fits fills registers");
    let end = typed(&mut vim, &format!("{}<Esc>", "Q".repeat(40)));
    assert_eq!((end, vim.notice().2), (Effect::Undo, SAID));
    vim.loaded(text.as_bytes());
    let now = kept(&vim);
    assert!(now.0 == stood.0, "the registers");
    // The marks `[`, `]` and `.` are where every undo puts them.
    assert_eq!((now.2, now.3, now.4), (stood.2, stood.3, stood.4));
    // An arrow ends the undo step, so one more change puts the rows back.
    typed(&mut vim, "1gg0l<C-v>G");
    let at = vim.position();
    let end = typed(&mut vim, &format!("c{}<Left><Esc>", "Q".repeat(40)));
    assert!(matches!(end, Effect::Edits(_)));
    assert!(vim.text() == text && kept(&vim).0 == stood.0);
    assert_eq!(vim.position(), at);
}
