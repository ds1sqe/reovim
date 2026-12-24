//! A change that puts in more text than one state takes: it is made
//! whole or not at all, and leaves everything as it was.

mod common;

use std::time::{Duration, Instant};

use common::{Vim, fed, on, tapped, typed};
use reovim_client_api::{reply, resolver::Reply};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::{
    CHANGE, Edit, Effect, Filled, Key, Mode, cuts, edited,
};
use reovim_search_api::search::Match;

const SAID: &str = "E: the change is over 15 MiB";
const COUNTED: &str = "E: count too large: the change is over 15 MiB";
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
}

/// What a count asks for is refused before any of it is made.
#[test]
fn a_count_too_large_leaves_everything_as_it_was() {
    let text = "ab cd\n\tef\ngh\n\nij kl\n";
    for (yank, keys) in [
        ("yiw", ["", "p", "P", "gp", "gP", "vp", "vP", "Vp"].as_slice()),
        ("yj", &["", "p", "P", "gp", "gP", "vlp", "VjP", "<C-v>jp"]),
        ("yy", &["", "p", "P", "gp", "gP", "vp", "Vp", "<C-v>jlp"]),
        ("jly<C-v>jy", &["p", "P", "gp", "vp", "Vp", "<C-v>jlp", "Gp"]),
        ("yiw", &["V>", "vj>", "<C-v>jl>", "jV>", "vG>"]),
    ] {
        for keys in keys.iter().filter(|keys| !keys.is_empty()) {
            counted_out(text, yank, keys, "20000000");
            counted_out(text, yank, keys, "9999999999");
            counted_out(text, yank, keys, "99999999999999999999");
        }
    }
}

/// `keys` with `count` before the last command of them.
fn counted_out(text: &str, yank: &str, keys: &str, count: &str) {
    let mut vim = on(text);
    typed(&mut vim, &format!("Gix<Esc>gg{yank}gg0"));
    let old = vim.text().to_string();
    let put = keys.trim_end_matches(['p', 'P', '>', 'g']);
    typed(&mut vim, &format!("{put}<Esc>gg0"));
    let stood = kept(&vim);
    let keys = format!("{put}{count}{}", &keys[put.len()..]);
    typed(&mut vim, &keys);
    assert_eq!(vim.notice().2, COUNTED, "{keys}");
    assert_eq!(vim.text(), old, "{keys}: the text");
    typed(&mut vim, "gg0");
    assert_eq!(kept(&vim), stood, "{keys}");
    typed(&mut vim, ".");
    assert_ne!(vim.text(), old, "{keys}: `.` is the change before");
    assert!(vim.text().len() == old.len() + 1, "{keys}");
}

/// The text pasted with `count` before the key that takes it in, and the
/// notice after it.
fn pasted_times(vim: &mut Vim, count: &str, key: &str, text: &str) {
    typed(vim, &format!("{count}{key}"));
    let paste = vim.pasted(text);
    vim.key(tapped(paste));
    if !key.is_empty() {
        typed(vim, "<Esc>");
    }
}

#[test]
fn a_count_too_large_before_a_paste_leaves_it_once_or_not_at_all() {
    let text = "ab\n";
    for (key, paste, once) in [
        ("", "xy", "ab\n"),
        ("", "x\n", "ab\n"),
        ("i", "xy", "xyab\n"),
        ("a", "x\ny", "ax\nyb\n"),
        ("I", "x\n", "x\nab\n"),
        ("A", "é", "abé\n"),
        ("o", "xy", "ab\nxy\n"),
        ("O", "xy", "xy\nab\n"),
    ] {
        for count in ["20000000", "9999999999", "99999999999999999999"] {
            let mut vim = on(text);
            pasted_times(&mut vim, count, key, paste);
            assert_eq!(vim.notice().2, COUNTED, "{count}{key}");
            assert_eq!(vim.text(), once, "{count}{key}");
            assert_eq!(vim.mode(), Mode::Normal, "{count}{key}");
            let mut vim = on(text);
            pasted_times(&mut vim, "3", key, paste);
            assert_eq!(vim.notice().2, "", "3{key}");
            let line = usize::from(matches!(key, "o" | "O"));
            let more = 3 * (paste.len() + line);
            assert_eq!(vim.text().len(), text.len() + more, "3{key}");
        }
    }
}

/// A count before `.` is one before the paste it puts in again.
#[test]
fn a_count_too_large_before_a_repeated_paste_puts_nothing_in() {
    let mut vim = on("ab\n");
    pasted_times(&mut vim, "", "", "xy");
    typed(&mut vim, "9999999999.");
    assert_eq!((vim.text(), vim.notice().2), ("axyb\n", COUNTED));
    // `.` keeps the last count before it, as in nvim.
    typed(&mut vim, "2.");
    assert_eq!(vim.text(), "axyxyxyb\n");
}

/// The size is worked out to the byte: the last count that fits is made.
#[test]
fn the_largest_count_that_fits_is_made() {
    // The text, the keys before the count and after it, the bytes one more
    // of it puts in, and those that are not of the count.
    for (text, begin, end, each, more) in [
        ("abc\n", "yiw", "p", 3, 0),
        ("abc\n", "yy", "P", 4, 0),
        ("abc\n", "ylvl", "p", 1, 0),
        ("abc\n", "yyvl", "p", 4, 1),
        ("a\nbc\n", "ylV", "p", 2, 0),
        ("ab\ncd\n", "<C-v>jy", "P", 2, 0),
        ("a\n", "V", ">", 1, 1),
        ("abc\nd\n", "l<C-v>", ">", 1, 1),
    ] {
        let most = (CHANGE - more) / each;
        for (count, said) in [(most, ""), (most + 1, COUNTED)] {
            let mut vim = on(text);
            typed(&mut vim, &format!("{begin}{count}{end}"));
            assert_eq!(vim.notice().2, said, "{begin}{count}{end}");
            let grew = vim.text().len() > CHANGE - 8;
            assert_eq!(grew, said.is_empty(), "{begin}{count}{end}");
        }
    }
}

/// Every row of a block fits alone, and all of them would take gigabytes.
#[test]
fn a_block_is_measured_over_all_its_rows() {
    let rows = "ab\n".repeat(3000);
    let far = format!("{}\n{}", "x".repeat(1 << 20), "\n".repeat(3000));
    let wide = format!("{}\n{rows}", "x".repeat(1000));
    for (text, keys) in [
        (&rows, "<C-v>Gy1000000p"),
        (&far, "j<C-v>Gygg$2p"),
        (&wide, "y$j<C-v>G1000p"),
        (&rows, "<C-v>G1000000Ix<Esc>"),
    ] {
        let mut vim = on(text);
        typed(&mut vim, keys);
        assert_eq!(vim.notice().2, COUNTED, "{keys}");
        let last = vim.text().len() - text.len();
        assert!(last <= 1, "{keys}: at most what was typed: {last}");
        assert!(vim.text().ends_with(&text[1..]), "{keys}");
    }
}

/// A count with no more to reach ends there, however large it is.
#[test]
fn a_large_count_of_words_stops_at_the_last_one() {
    for (keys, left) in [("9999999999dw", ""), ("w9999999999dW", "ab ")] {
        let mut vim = on("ab cd\nef\n");
        typed(&mut vim, keys);
        assert_eq!(vim.text().trim_end_matches('\n'), left, "{keys}");
    }
}

/// A count goes round the matches as so many `n` do.
#[test]
fn a_large_count_goes_round_the_matches() {
    let text = "ab ab\nx\nab\n\n ab";
    let found: Vec<_> = text
        .match_indices("ab")
        .map(|(at, _)| Match { over: Rd(0), at: at as u64, len: 2 })
        .collect();
    let searched = |start: &str| {
        let mut vim = on(text);
        typed(&mut vim, start);
        let epoch = vim.epoch();
        vim.matched(epoch, &found, Filled::Whole);
        vim
    };
    for way in ["n", "N"] {
        let mut steps = searched("/q<CR>");
        let mut places = Vec::new();
        for count in 1..=20 {
            typed(&mut steps, way);
            places.push(steps.position());
            let mut vim = searched("/q<CR>");
            typed(&mut vim, &format!("{count}{way}"));
            assert_eq!(vim.position(), steps.position(), "{count}{way}");
        }
        let mut vim = searched("/q<CR>");
        typed(&mut vim, &format!("9999999999{way}"));
        assert_eq!(vim.position(), places[(9_999_999_999 - 1) % 4], "{way}");
    }
}

/// A round takes each match once, however many there are.
#[test]
fn a_large_count_ends_among_many_matches() {
    let lines = 50_000;
    let mut vim = on(&"ab\n".repeat(lines));
    typed(&mut vim, "/ab<CR>");
    let found: Vec<_> = (0..lines as u64)
        .map(|line| Match { over: Rd(0), at: line * 3, len: 2 })
        .collect();
    let epoch = vim.epoch();
    vim.matched(epoch, &found, Filled::Whole);
    let began = Instant::now();
    for way in ["n", "N"] {
        typed(&mut vim, &format!("gg{lines}{way}"));
        assert_eq!(vim.position(), (0, 0), "{way}");
        typed(&mut vim, &format!("gg9999999999{way}"));
        let on = 9_999_999_999 % lines;
        let on = if way == "n" { on } else { lines - on };
        assert_eq!(vim.position(), (on, 0), "{way}");
    }
    // Far over what it takes, and far under the hours of a walk of the
    // whole list at each match.
    assert!(began.elapsed() < Duration::from_secs(20));
}

/// Short rows filled up to a far cell, and one text on many rows, are
/// large with no count.
#[test]
fn a_block_put_is_measured_with_its_blanks_and_on_every_row() {
    let far = format!("{}\n", "x".repeat(2000)) + &"\n".repeat(9000);
    let mut vim = on(&far);
    typed(&mut vim, "G<C-v>gg");
    typed(&mut vim, "y$gg$p");
    assert_eq!(vim.notice().2, SAID);
    assert!(vim.text() == far, "the text");
    let rows = "a\n".repeat(2000);
    let mut vim = on(&format!("{rows}{}", "y".repeat(9000)));
    typed(&mut vim, "Gy$gg<C-v>1999jp");
    assert_eq!(vim.notice().2, SAID);
    typed(&mut vim, "1000ggy$gg<C-v>1999jp");
    assert_eq!(vim.notice().2, "");
}

#[test]
fn a_register_too_large_to_put_so_often_is_refused() {
    for (keys, said) in [("300p", COUNTED), ("200p", "")] {
        let mut vim = on(&rows()[..2 * ROW]);
        typed(&mut vim, &format!("yy{keys}"));
        assert_eq!(vim.notice().2, said, "{keys}");
    }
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
    assert_eq!((vim.text(), vim.notice().2), ("cz\n", COUNTED));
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
    // An arrow ends the undo step: each is undone, and nothing is added.
    for (keys, steps) in [("<Left>", 1), ("<Left>Z", 2)] {
        typed(&mut vim, "1gg0l<C-v>G");
        let at = vim.position();
        let first = format!("c{}", "Q".repeat(40));
        typed(&mut vim, &first);
        let half = String::from(vim.text());
        let end = typed(&mut vim, &format!("{keys}<Esc>"));
        assert_eq!((end, vim.notice().2), (Effect::Undo, SAID));
        if steps == 2 {
            vim.loaded(half.as_bytes());
            assert!(vim.undoes_on(), "the step before the arrow");
        }
        vim.loaded(text.as_bytes());
        assert!(!vim.undoes_on(), "{keys}: no change before the insert");
        assert!(vim.text() == text && kept(&vim).0 == stood.0);
        assert_eq!(vim.position(), at);
    }
}
