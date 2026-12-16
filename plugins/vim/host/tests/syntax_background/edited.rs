//! A shifted marker must never hide a replacement, even in a window
//! that first displays the draft after typing.

use super::super::{Clip, Table, opened};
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
