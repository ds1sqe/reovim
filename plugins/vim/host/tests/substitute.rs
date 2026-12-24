//! `:s` over a range through the real frame: one edit reaches the
//! draft however many lines changed, and one undo takes it back.

mod common;

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::Clip;
use reovim_client_tui::Tui;
use reovim_kernel_interface::Kind;
use reovim_plugin_vim::CHANGE;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, finish_write, opened, said, save_state, typed};
use reovim_sdk::ops;

fn scene(name: &str, text: &[u8]) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("note", text);
    let host = rig.utilities();
    let editor = Editor::new();
    let plugins = common::one(editor.clone());
    let mut tui =
        opened(&host, plugins, Clip::none(), "", Some("note"), None).unwrap();
    tui.frame(80, 24).unwrap();
    (rig, host, editor, tui)
}

/// Once the save ends, the file holds `new`. If not, say what the save
/// did: one refused leaves the file as it was, and is no wrong write.
fn saved(rig: &Rig, host: &Host, tui: &mut Tui, new: &str, name: &str) {
    finish_write(host, tui);
    let disk = rig.disk("note");
    if disk == new.as_bytes() {
        return;
    }
    let same = disk.iter().zip(new.as_bytes()).take_while(|(a, b)| a == b);
    panic!(
        "{name}: the file has {} bytes for {}, the first {} right; {:?}; {:?}",
        disk.len(),
        new.len(),
        same.count(),
        save_state(host),
        said(tui),
    );
}

/// How many edits the draft took while `keys` ran.
fn edits(host: &Rc<Host>, tui: &mut Tui, keys: &str) -> usize {
    let ctx = host.own();
    let draft = tui.over().unwrap();
    let _held = ops::watch(&ctx, draft).unwrap();
    let cursor = ops::since(&ctx, 0).unwrap().1;
    typed(tui, keys);
    let events = ops::since(&ctx, cursor).unwrap().0;
    events.iter().filter(|e| e.rd == draft && e.kind == Kind::Modify).count()
}

#[test]
fn a_range_reaches_the_draft_as_one_edit_and_one_undo_step() {
    let (rig, host, editor, mut tui) =
        scene("substitute-one", "o,o\nx\n界o\nx\no,".as_bytes());
    let one = edits(&host, &mut tui, ":1s/o/0/<CR>");
    typed(&mut tui, "u");
    assert_eq!(edits(&host, &mut tui, ":%s/[o,]/(&)\\r/g<CR>"), one);
    let changed = "(o)\n(,)\n(o)\n\nx\n界(o)\n\nx\n(o)\n(,)\n\n";
    assert_eq!(editor.text(), changed);
    typed(&mut tui, ":w<CR>");
    finish_write(&host, &mut tui);
    assert_eq!(rig.disk("note"), changed.as_bytes(), "the draft agrees");
    typed(&mut tui, "u");
    assert_eq!(editor.text(), "o,o\nx\n界o\nx\no,");
    typed(&mut tui, "<C-r>");
    assert_eq!(editor.text(), changed);
}

/// Lines joined, with and without text between them, are one edit too.
#[test]
fn lines_joined_reach_the_draft_and_the_file_as_one_edit() {
    let old = "o\r\n\nx 界\n\ty\nz\n";
    let (rig, host, editor, mut tui) = scene("join", old.as_bytes());
    let one = edits(&host, &mut tui, ":1s/o/0/<CR>");
    typed(&mut tui, "u");
    for (line, new) in [
        (":%s/\\n//", "o\rx 界\tyz\n"),
        (":%s/\\n\\n/\\r/g", "o\r\nx 界\n\ty\nz\n"),
        (":%s/\\_s\\+/-/g", "o\r-x-界-y-z-\n"),
        (":g/^/s/\\n\\t/;/", "o\r\n\nx 界;y\nz\n"),
    ] {
        assert_eq!(edits(&host, &mut tui, &format!("{line}<CR>")), one);
        assert_eq!(editor.text(), new, "{line}");
        typed(&mut tui, ":w<CR>");
        finish_write(&host, &mut tui);
        assert_eq!(rig.disk("note"), new.as_bytes(), "{line}");
        typed(&mut tui, "u");
        assert_eq!(editor.text(), old, "{line} undone");
    }
}

#[test]
fn a_transcript_keeps_its_entry_when_lines_above_it_change_too() {
    let (_rig, _host, editor, mut tui) = scene("substitute-repl", b"a\n");
    typed(&mut tui, ":FipeRepl<CR>");
    typed(&mut tui, "x = 2<CR>");
    typed(&mut tui, "x + 1<Esc>:%s/[12]/3000/<CR>A<CR>");
    // The entry alone runs, over the `x` of before: the line above it
    // now reads `x = 3000`, three longer, and is not run again.
    let text = editor.text();
    assert!(text.starts_with("fipe> x = 3000\n"), "{text:?}");
    assert!(text.contains("fipe> x + 3000\n3002\n"), "{text:?}");
}

/// Past what one edit of a call carries, every byte still lands, as
/// one change; a line's wide characters are never split between two.
#[test]
fn a_change_wider_than_one_edit_carries_lands_whole() {
    let old = "o界\n".repeat(600_000);
    let (rig, host, editor, mut tui) = scene("substitute-wide", old.as_bytes());
    let one = edits(&host, &mut tui, ":1s/o/o/<CR>");
    assert_eq!(edits(&host, &mut tui, "gggUG"), one, "one operator");
    assert!(editor.text() == old.replace('o', "O"), "all of it");
    assert_eq!(edits(&host, &mut tui, ":%s/O/0/<CR>"), one);
    let new = old.replace('o', "0");
    assert!(editor.text() == new, "the screen's text");
    typed(&mut tui, ":w<CR>");
    saved(&rig, &host, &mut tui, &new, "the edit");
}

/// The text between two lines far apart is more than one state holds,
/// and a file this large has room for one more state, not two.
#[test]
fn two_lines_at_both_ends_of_a_large_file_change_and_write() {
    let middle = format!("{}\n", "-".repeat(1 << 20)).repeat(22);
    let old = format!("one\n{middle}one\n");
    let (rig, host, editor, mut tui) = scene("substitute-far", old.as_bytes());
    typed(&mut tui, ":%s/^one/three/<CR>");
    let new = format!("three\n{middle}three\n");
    assert!(editor.text() == new, "the screen's text");
    typed(&mut tui, ":w<CR>");
    saved(&rig, &host, &mut tui, &new, "the edit");
}

/// A file past what a draft keeps pending with 500 lines changed, too
/// many for each to be sent alone: one call still takes them.
#[test]
fn more_lines_than_a_call_takes_change_across_a_large_file() {
    let long = "-".repeat((20 << 20) / 500);
    let old = format!("one {long}\n").repeat(500);
    let new = format!("three {long}\n").repeat(500);
    lands("substitute-many", &old, ":%s/^one/three/<CR>", &new);
}

/// Larger than one edit of a call, and still one change.
#[test]
fn a_shift_and_a_put_of_a_whole_file_land_whole() {
    let old = "a line of some words\n".repeat(70_000);
    lands("whole-shift", &old, "gg>G", &old.replace("a line", "\ta line"));
    let (first, rest) = old.split_at(21);
    let new = format!("{first}{old}{rest}");
    lands("whole-put", &old, "yGp", &new);
}

/// The most a count puts in is one step with the text typed before it.
#[test]
fn the_largest_counted_insert_is_undone_in_one_step() {
    let lines = "abc\n".repeat(CHANGE / 4);
    let keys = format!("{}iabc<CR><Esc>", CHANGE / 4);
    lands("count-most", "one\n", &keys, &format!("{lines}one\n"));
    let keys = format!("{}oabc<Esc>", CHANGE / 4);
    lands("lines-most", "one\n", &keys, &format!("one\n{lines}"));
}

/// `keys` make `new` of `old`: on the screen, in the file, and through
/// undo and redo, with no state between the two.
fn lands(name: &str, old: &str, keys: &str, new: &str) {
    let (rig, host, editor, mut tui) = scene(name, old.as_bytes());
    typed(&mut tui, keys);
    assert!(editor.text() == new, "{name}: the screen's text");
    typed(&mut tui, "u");
    assert!(editor.text() == old, "{name}: undone in one step");
    typed(&mut tui, "<C-r>");
    assert!(editor.text() == new, "{name}: and redone");
    typed(&mut tui, ":w<CR>");
    saved(&rig, &host, &mut tui, new, name);
}

/// `keys` over `old` change nothing at all and say why; the file takes a
/// change after it as ever.
fn refuses(name: &str, old: &str, keys: &str) {
    let (rig, host, editor, mut tui) = scene(name, old.as_bytes());
    assert_eq!(edits(&host, &mut tui, keys), 0, "{name}: nothing is sent");
    assert_eq!(said(&mut tui), "E: the change is over 15 MiB", "{name}");
    assert!(editor.text() == old, "{name}: the screen's text");
    typed(&mut tui, "u");
    assert!(editor.text() == old, "{name}: nothing to undo");
    typed(&mut tui, "ggx");
    assert!(editor.text() == old[1..], "{name}");
    typed(&mut tui, ":w<CR>");
    saved(&rig, &host, &mut tui, &old[1..], name);
}

/// A line of the most bytes one change puts in, without its break.
fn line(extra: usize) -> String {
    format!("{}\n", "o".repeat(CHANGE + extra))
}

#[test]
fn one_operator_at_the_limit_lands_and_a_byte_more_is_refused() {
    let old = line(0);
    lands("limit-one", &old, "gUU", &old.replace('o', "O"));
    refuses("limit-one-more", &line(1), "gUU");
}

#[test]
fn a_range_at_the_limit_lands_and_a_byte_more_is_refused() {
    // Every line changes at its start, and what lies between the first
    // `o` and the last goes with them; 225 of the stretches do not.
    let rows = |lines: usize, short: usize| {
        let mut text = format!("o{}\n", "-".repeat(1022)).repeat(lines);
        text.replace_range(1..=short, "");
        text
    };
    let size = |lines: usize| lines + (lines - 226) * 1023;
    let lines = (227..20_000).find(|&lines| size(lines) > CHANGE).unwrap();
    let old = rows(lines, size(lines) - CHANGE);
    lands("limit-range", &old, ":%s/o/O/<CR>", &old.replace('o', "O"));
    let old = rows(lines, size(lines) - CHANGE - 1);
    refuses("limit-range-more", &old, ":%s/o/O/<CR>");
}

/// The changes that once left a state without a part of the file.
#[test]
fn a_change_over_a_large_file_is_whole_or_not_at_all() {
    let rows = "a line of some words\n".repeat(760_000);
    refuses("large-case", &rows, "gggUG");
    refuses("large-shift", &rows, "gg>G");
    refuses("large-range", &rows, ":%s/o/0/g<CR>");
    refuses("large-line", &line(1 << 19), ":%s/o/0/g<CR>");
}

/// The changes of one macro may pass the limit together: undo then takes
/// more steps, but each stops after a whole change.
#[test]
fn a_macro_past_the_limit_in_all_never_stops_inside_a_change() {
    let row = format!("{}\n", "x".repeat((5 << 20) - 8));
    let (rig, host, editor, mut tui) = scene("limit-macro", row.as_bytes());
    typed(&mut tui, "yyqaPPPPquuuu");
    assert!(editor.text() == row, "back to one line");
    typed(&mut tui, "@a");
    let mut text = editor.text();
    assert!(text == row.repeat(5), "four puts");
    while text != row {
        typed(&mut tui, "u");
        let less = editor.text();
        assert!(less.len() < text.len(), "undo goes on");
        assert!(less == row.repeat(less.len() / row.len()), "whole lines");
        text = less;
    }
    typed(&mut tui, "ix<Esc>:w<CR>");
    saved(&rig, &host, &mut tui, &format!("x{row}"), "after the macro");
}

/// Rows too wide for a letter put on each to go down as one change. A
/// `c` on 1,864 of them is one, and is not with 40 letters on each.
fn wide(rows: usize) -> String {
    format!("ab o {}\n", "x".repeat(9_594)).repeat(rows)
}

/// After `begin` over a block, `keys` end its insert, which is refused:
/// the row typed on, and what `c` took, are as they were, and one `u`
/// takes the change before.
fn block_refused(rows: usize, begin: &str, keys: &str) {
    let old = wide(rows);
    let (_rig, host, editor, mut tui) = scene("block", old.as_bytes());
    typed(&mut tui, "ggyl3ggx");
    let stood = editor.text();
    typed(&mut tui, &format!("1gg0l{begin}<Esc>"));
    let at = editor.position();
    let register = editor.register();
    typed(&mut tui, &format!("1gg0l{begin}{keys}<Esc>"));
    assert_eq!(editor.message(), "E: the change is over 15 MiB", "{keys}");
    assert!(editor.text() == stood, "{keys}: the screen's text");
    let draft = ops::bytes(&host.own(), tui.over().unwrap()).unwrap();
    assert!(draft == stood.as_bytes(), "{keys}: the draft");
    assert_eq!(editor.position(), at, "{keys}: the cursor");
    assert_eq!(editor.register(), register, "{keys}: the register");
    typed(&mut tui, "gg.");
    assert_eq!(editor.text().len(), stood.len() - 1, "{keys}: Normal, `.`");
    typed(&mut tui, "u");
    assert!(editor.text() == stood, "{keys}: `.` undone");
    typed(&mut tui, "u");
    assert!(editor.text() == old, "{keys}: the change before undone");
}

#[test]
fn a_block_insert_too_large_at_escape_is_taken_back_whole() {
    block_refused(1_900, "<C-v>G", "IQQ");
    block_refused(1_900, "<C-v>G$", "AQQ");
    block_refused(1_864, "<C-v>G", &format!("c{}", "Q".repeat(40)));
}

/// An arrow key ends an undo step inside the insert: undo goes past
/// each of them, and none is left to take back.
#[test]
fn a_block_insert_refused_after_an_arrow_leaves_no_step_of_it() {
    block_refused(1_900, "<C-v>G", "IQQ<Left>Q");
    block_refused(1_900, "<C-v>G", "IQQ<Left>Q<Left>Q");
    let typed = "Q".repeat(40);
    block_refused(1_864, "<C-v>G", &format!("c{typed}<Left>Q"));
}

/// What a `c` takes from wide rows and what Escape puts there are each
/// more than half of what one step holds, and one step still.
#[test]
fn a_change_of_a_large_block_is_undone_by_one_u() {
    for rows in [900, 1_864] {
        let old = wide(rows);
        let (_rig, host, editor, mut tui) = scene("large", old.as_bytes());
        typed(&mut tui, "x0<C-v>GlcQZ<Esc>");
        let row = |now: &str| now.replace("ab o", "QZ o");
        let first = row(&old).replacen("QZ o", "QZo", 1);
        assert!(editor.text() == first, "{rows}: every row");
        let draft = ops::bytes(&host.own(), tui.over().unwrap()).unwrap();
        assert!(draft == first.as_bytes(), "{rows}: the draft");
        typed(&mut tui, "u");
        assert!(editor.text() == old[1..], "{rows}: one step");
        typed(&mut tui, "<C-r>");
        assert!(editor.text() == first, "{rows}: and back");
        typed(&mut tui, "uu");
        assert!(editor.text() == old, "{rows}: `x` is a step of its own");
    }
}

/// An arrow key ends an undo step inside the insert, and a macro is one
/// step with what it did before: one more edit takes the insert back.
#[test]
fn a_block_insert_refused_leaves_the_changes_of_its_macro() {
    let old = wide(1_900);
    let (_rig, _host, editor, mut tui) = scene("macro", old.as_bytes());
    typed(&mut tui, "gg0<C-v>GIQQ<Left>Q<Esc>");
    assert!(editor.text() == old, "after an arrow");
    typed(&mut tui, "qagg0xj0<C-v>GIQQ<Esc>rZq");
    typed(&mut tui, "uu");
    assert!(editor.text() == old, "recorded and undone");
    typed(&mut tui, "@a");
    assert_eq!(editor.message(), "E: the change is over 15 MiB");
    assert!(editor.text() == old[1..], "`x` stays, `rZ` is not run");
    typed(&mut tui, "u");
    assert!(editor.text() == old, "one step");
}
