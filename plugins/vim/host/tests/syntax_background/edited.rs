//! A shifted marker must never hide a replacement, even in a window
//! that first displays the draft after typing.

use super::super::{Clip, Frame, Table, opened};
use super::{
    Editor, Host, Rig, Step, Tui, frame, install, jobs, load, settled, typed,
};
use std::rc::Rc;

const TITLE: &[u8] = b"# Title\nnext\n\n`code`\n";

fn child(test: &str) -> bool {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_some() {
        return true;
    }
    super::super::subprocess(
        &format!("background::edited::{test}"),
        &install(),
    );
    false
}

fn note(rig: &Rig, source: &[u8]) -> (Rc<Host>, Tui, Rc<Editor>) {
    rig.file("note.md", source);
    load(rig, None);
    let host = rig.utilities();
    let vim = Editor::new();
    let held = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note.md"), None).unwrap();
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    settled(&host, &mut tui, &vim);
    (host, tui, vim)
}

fn split(source: &[u8], replace: &str, keys: &str, expected: &str) {
    let rig = Rig::new("split-during-edit");
    let (host, mut tui, vim) = note(&rig, source);
    typed(&mut tui, "j");
    settled(&host, &mut tui, &vim);
    let before = frame(&mut tui);
    assert!(!before.lines[0].contains(['#', '`']));
    typed(&mut tui, "gg");
    frame(&mut tui);
    jobs::arm();
    typed(&mut tui, replace);
    let original = frame(&mut tui);
    jobs::wait_held();
    typed(&mut tui, keys);
    let first = frame(&mut tui);
    let step = tui.tick().unwrap();
    let again = frame(&mut tui);
    let held = jobs::held();
    jobs::release();
    assert!(held);
    assert_eq!(step, Step::Changed);
    assert_eq!(original.cursor.0, 1);
    assert!(original.lines[0].contains(expected));
    for screen in [first, again] {
        let text = screen.lines.join("\n");
        assert_eq!(text.matches(expected).count(), 2, "{text}");
        assert_eq!(text.matches("code").count(), 2);
        assert!(!text.contains("`code`"));
    }
    settled(&host, &mut tui, &vim);
    let exact = frame(&mut tui).lines.join("\n");
    assert_eq!(exact.matches(expected).count(), 2);
}

#[test]
fn a_vertical_split_shows_the_replacement_heading() {
    if child("a_vertical_split_shows_the_replacement_heading") {
        split(TITLE, "r!j", "<C-w>v", "! Title");
    }
}

#[test]
fn a_horizontal_split_shows_the_replacement_heading() {
    if child("a_horizontal_split_shows_the_replacement_heading") {
        split(TITLE, "r!j", "<C-w>s", "! Title");
    }
}

#[test]
fn a_split_shows_the_letter_that_replaced_a_backtick() {
    if child("a_split_shows_the_letter_that_replaced_a_backtick") {
        let source = b"`word`\nnext\n\n`code`\n";
        split(source, "rXj", "<C-w>v", "Xword");
    }
}

fn put_above(source: &[u8], word: &str) {
    let rig = Rig::new("put-above");
    let (host, mut tui, vim) = note(&rig, source);
    typed(&mut tui, "j");
    settled(&host, &mut tui, &vim);
    assert_eq!(frame(&mut tui).lines[0], word);
    typed(&mut tui, "ggyy");
    frame(&mut tui);
    jobs::arm();
    typed(&mut tui, "P2j");
    let first = frame(&mut tui);
    jobs::wait_held();
    typed(&mut tui, "<C-w>v");
    let split = frame(&mut tui);
    let step = tui.tick().unwrap();
    let again = frame(&mut tui);
    let held = jobs::held();
    jobs::release();
    assert!(held);
    assert_eq!(step, Step::Changed);
    settled(&host, &mut tui, &vim);
    let exact = frame(&mut tui);
    for (screen, copies) in [(&first, 1), (&split, 2), (&again, 2), (&exact, 2)]
    {
        assert_eq!(screen.cursor.0, 2);
        for line in &screen.lines[..2] {
            assert_eq!(line.matches(word).count(), copies, "{line:?}");
        }
        assert_eq!(screen.lines[4].matches("code").count(), copies);
        assert!(!screen.lines[4].contains('`'));
    }
    assert!(!exact.lines[..2].iter().any(|s| s.contains(['#', '`'])));
}

#[test]
fn putting_a_title_above_itself_keeps_both_titles_visible() {
    if child("putting_a_title_above_itself_keeps_both_titles_visible") {
        put_above(TITLE, "Title");
    }
}

#[test]
fn putting_inline_code_above_itself_keeps_both_copies_visible() {
    if child("putting_inline_code_above_itself_keeps_both_copies_visible") {
        put_above(b"`word`\nnext\n\n`code`\n", "word");
    }
}

#[test]
fn pastes_on_both_sides_leave_the_original_capture_in_the_middle() {
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::ops;
    use reovim_syntax_api::view;

    if !child("pastes_on_both_sides_leave_the_original_capture_in_the_middle") {
        return;
    }
    let rig = Rig::new("surround-title");
    let (host, mut tui, vim) = note(&rig, b"# Title\nnext");
    let own = host.own();
    let syntax = ops::lookup(&own, tui.over().unwrap(), "syntax").unwrap();
    let h = own.open(syntax, Rights::READ).unwrap();
    typed(&mut tui, "yy");
    jobs::arm();
    typed(&mut tui, "P2j");
    frame(&mut tui);
    jobs::wait_held();
    typed(&mut tui, "2Gpj");
    let three = frame(&mut tui);
    let mut ctx: &dyn Calls = &own;
    // Ask for the same viewport as the pane while its query is pending.
    let to = vim.text().len() as u64;
    let pending =
        view::Call(&mut ctx, h).decorations(view::Range { from: 0, to });
    let held = jobs::held();
    jobs::release();
    ops::close(&own, h).unwrap();
    assert!(held);
    let answer = pending.unwrap();
    assert!(!answer.settled);
    let spans: Vec<_> =
        answer.items.iter().map(|c| (c.kind.as_str(), c.at, c.len)).collect();
    assert_eq!(spans, [("heading", 8, 8), ("marker", 8, 2)]);
    assert!(three.lines[..3].iter().all(|s| s.contains("Title")));
    settled(&host, &mut tui, &vim);
    assert_eq!(frame(&mut tui).lines[..3], ["Title", "Title", "Title"]);
}

fn held_put(tui: &mut Tui, keys: &str) -> (Frame, Frame) {
    frame(tui);
    jobs::arm();
    typed(tui, keys);
    let first = frame(tui);
    jobs::wait_held();
    let step = tui.tick().unwrap();
    let again = frame(tui);
    let held = jobs::held();
    jobs::release();
    assert!(held);
    assert_eq!(step, Step::Changed);
    (first, again)
}

#[test]
fn putting_a_different_title_keeps_the_next_marker_concealed() {
    if !child("putting_a_different_title_keeps_the_next_marker_concealed") {
        return;
    }
    let rig = Rig::new("put-different");
    let source = b"# Left\n\n# Right\nnext\n\n`code`\n";
    let (host, mut tui, vim) = note(&rig, source);
    typed(&mut tui, "j<C-w>v");
    settled(&host, &mut tui, &vim);
    let before = frame(&mut tui);
    assert_eq!(before.lines[2].matches("Right").count(), 2);
    assert!(!before.lines[2].contains('#'));
    typed(&mut tui, "ggyy3G");
    let (first, again) = held_put(&mut tui, "P2j");
    settled(&host, &mut tui, &vim);
    let exact = frame(&mut tui);
    for screen in [&first, &again, &exact] {
        assert_eq!(screen.cursor.0, 4);
        assert_eq!(screen.lines[2].matches("Left").count(), 2);
        assert_eq!(screen.lines[3].matches("Right").count(), 2);
        assert!(!screen.lines[3].contains('#'), "{:?}", screen.lines[3]);
        assert!(!screen.lines[6].contains('`'));
    }
    assert!(!exact.lines[2].contains('#'));
}

#[test]
fn replacing_a_block_keeps_matching_titles_on_both_edges() {
    if !child("replacing_a_block_keeps_matching_titles_on_both_edges") {
        return;
    }
    let rig = Rig::new("replace-block");
    let source = concat!(
        "# First\nnew text\n# Last\n\n",
        "# First\nold\n# Last\nnext\n\n`code`\n"
    );
    let (host, mut tui, vim) = note(&rig, source.as_bytes());
    let before = frame(&mut tui);
    assert_eq!(before.lines[4..7], ["First", "old", "Last"]);
    typed(&mut tui, "3yy5GV2j");
    let (first, again) = held_put(&mut tui, "p3j");
    settled(&host, &mut tui, &vim);
    for screen in [first, again, frame(&mut tui)] {
        assert_eq!(screen.cursor.0, 7);
        assert_eq!(screen.lines[4..7], ["First", "new text", "Last"]);
        assert_eq!(screen.lines[9], "code");
    }
}

#[test]
fn closing_the_original_keeps_the_replacement_visible() {
    if !child("closing_the_original_keeps_the_replacement_visible") {
        return;
    }
    let rig = Rig::new("close-during-edit");
    let (host, mut tui, vim) = note(&rig, TITLE);
    let draft = tui.over();
    jobs::arm();
    typed(&mut tui, "r!j");
    frame(&mut tui);
    jobs::wait_held();
    typed(&mut tui, "<C-w>v");
    let both = frame(&mut tui);
    typed(&mut tui, "<C-w>l<C-w>c");
    let remaining = frame(&mut tui);
    let step = tui.tick().unwrap();
    let again = frame(&mut tui);
    let held = jobs::held();
    jobs::release();
    assert!(held);
    assert_eq!(step, Step::Changed);
    assert_eq!(tui.over(), draft);
    assert_eq!(both.lines[0].matches("Title").count(), 2);
    assert_eq!(remaining.cursor.0, 1);
    assert_eq!(remaining.lines[0], "! Title");
    assert_eq!(again.lines[0], "! Title");
    settled(&host, &mut tui, &vim);
    assert_eq!(frame(&mut tui).lines[0], "! Title");
}

#[test]
fn a_hidden_draft_keeps_the_replacement_without_an_old_window() {
    if !child("a_hidden_draft_keeps_the_replacement_without_an_old_window") {
        return;
    }
    let rig = Rig::new("return-during-edit");
    rig.file("other.txt", b"Other file\n");
    let (host, mut tui, vim) = note(&rig, TITLE);
    let draft = tui.over();
    typed(&mut tui, "j<C-w>v");
    settled(&host, &mut tui, &vim);
    typed(&mut tui, ":e other.txt<CR>");
    settled(&host, &mut tui, &vim);
    let other = tui.over();
    assert_ne!(draft, other);
    typed(&mut tui, "<C-w>lgg");
    settled(&host, &mut tui, &vim);
    assert_eq!(draft, tui.over());
    jobs::arm();
    typed(&mut tui, "r!j");
    frame(&mut tui);
    jobs::wait_held();
    typed(&mut tui, ":hide<CR>");
    let hidden = frame(&mut tui);
    let current = tui.over();
    typed(&mut tui, "<C-^>2G");
    let back = frame(&mut tui);
    let step = tui.tick().unwrap();
    let again = frame(&mut tui);
    let held = jobs::held();
    jobs::release();
    assert!(held);
    assert_eq!(current, other);
    assert_eq!(hidden.lines[0], "Other file");
    assert_eq!(tui.over(), draft);
    assert_eq!(back.cursor.0, 1);
    assert_eq!(step, Step::Changed);
    for screen in [back, again] {
        assert_eq!(screen.lines[0], "! Title");
        assert_eq!(screen.lines[3], "code");
    }
    settled(&host, &mut tui, &vim);
    assert_eq!(frame(&mut tui).lines[0], "! Title");
}
