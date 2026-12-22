//! A file that is not UTF-8: the text view shows it, copies and saves its
//! bytes, and leaves every edit of them to `:mount hex`.

mod common;

use std::rc::Rc;

use common::{completed, one};
use reovim_client::Host;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim::NOT_UTF8;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use reovim_sdk::ops;
use reovim_text_api::text;

const LATIN: &[u8] = b"\xba123456\nsecond\ncaf\xe9\n";
/// The files of the table, by what is wrong with each.
const FILES: [(&str, &[u8]); 6] = [
    ("one-byte", b"\xba123456\nsecond\n"),
    ("latin1", LATIN),
    ("utf16", b"\xff\xfeo\0n\0e\0\n\0t\0w\0o\0\n\0"),
    ("cut-at-end", b"one\ntwo\nthree \xe2\x82"),
    ("nul", b"a\0b\xff\nsecond\n"),
    ("no-last-newline", b"\xba1\n2"),
];
/// Keys and commands that change a text.
const CHANGES: [&str; 29] = [
    "rY",
    "x",
    "ddp",
    "dd",
    "p",
    "J",
    "A!<Esc>",
    "iQ<Esc>",
    "oab<Esc>",
    "RQ<Esc>",
    "cwx<Esc>",
    "GA<CR>x<Esc>",
    "gUU",
    ">>",
    "Vd",
    "<C-v>jd",
    "<C-v>jIx<Esc>",
    "3.",
    "qax<Esc>q@a",
    ":s/./Y/<CR>",
    ":%s/$/!/<CR>",
    ":g/./d<CR>",
    ":g/./normal x<CR>",
    ":2d<CR>",
    ":1m$<CR>",
    ":1t.<CR>",
    ":1,2j<CR>",
    ":put<CR>",
    "ggvG$d<Esc>",
];

struct Scene {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Scene {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let rig = Rig::new(name);
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        rig.file("f", bytes);
        rig.file("good", b"good one\ntwo\n");
        let (host, editor, tui) = client(&rig);
        Self { rig, host, editor, tui }
    }

    fn go(&mut self, keys: &str) -> String {
        completed(&self.host, &mut self.tui, keys);
        self.editor.message()
    }

    /// The bytes of the draft shown, unsaved edits among them.
    fn draft(&self) -> Vec<u8> {
        ops::bytes(&self.host.own(), self.tui.over().unwrap()).unwrap()
    }
}

fn client(rig: &Rig) -> (Rc<Host>, Rc<Editor>, Tui) {
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let mut tui =
        opened(&host, table, rig.clipping(), "", Some("f"), None).unwrap();
    tui.frame(80, 24).unwrap();
    (host, editor, tui)
}

#[test]
fn no_change_of_the_text_reaches_the_bytes() {
    for (name, bytes) in FILES {
        // The registers and the last change come from a text that is UTF-8.
        let mut scene = Scene::new(&format!("not-utf8-{name}"), bytes);
        scene.go(":e good<CR>xyiw:w<CR>:e f<CR>");
        for keys in CHANGES {
            scene.go("gg0");
            let said = scene.go(keys);
            assert_eq!(scene.draft(), bytes, "{name} {keys}: {said}");
            let said = scene.go("<Esc>u:w<CR>");
            assert_eq!(scene.rig.disk("f"), bytes, "{name} {keys}: {said}");
        }
        assert_eq!(scene.go("ggrY"), NOT_UTF8, "{name}");
        assert_eq!(scene.go(":s/^/Y/<CR>"), NOT_UTF8, "{name}");
        assert_eq!(scene.go(":g/^/d<CR>"), NOT_UTF8, "{name}");
        // What was yanked and changed before is still there.
        scene.go(":e good<CR>.\"0P");
        assert_eq!(scene.draft(), b"oodod one\ntwo\n", "{name}");
    }
}

#[test]
fn an_edit_by_place_from_any_caller_is_refused() {
    let scene = Scene::new("not-utf8-direct", LATIN);
    let ctx = scene.host.own();
    let mut calls = &ctx as &dyn Calls;
    let rights = Rights::READ | Rights::WRITE;
    let h = ctx.open(scene.tui.over().unwrap(), rights).unwrap();
    let edit = text::Edit { at: 0, len: 3, text: "Y".into() };
    let edited = text::Call(&mut calls, h).replace(edit.clone());
    assert_eq!(edited, Err(Error::Denied));
    let edited = text::Call(&mut calls, h)
        .replace_many(text::Many { expected: 0, edits: vec![edit] });
    assert_eq!(edited, Err(Error::Denied));
    assert_eq!(ops::write(&ctx, h, 3, b"Y".to_vec()), Err(Error::Denied));
    assert_eq!(scene.draft(), LATIN);
}

#[test]
fn a_write_of_all_or_of_some_lines_copies_the_bytes() {
    let mut scene = Scene::new("not-utf8-copy", b"\xba1\ntwo\n\xe93");
    scene.go(":w<CR>");
    assert_eq!(scene.rig.disk("f"), b"\xba1\ntwo\n\xe93");
    scene.go(":w all<CR>");
    assert_eq!(scene.rig.disk("all"), b"\xba1\ntwo\n\xe93");
    scene.go(":1,2w some<CR>");
    assert_eq!(scene.rig.disk("some"), b"\xba1\ntwo\n");
    scene.go(":wa<CR>");
    assert_eq!(scene.rig.disk("f"), b"\xba1\ntwo\n\xe93");
    scene.go(":2,3w!<CR>");
    assert_eq!(scene.rig.disk("f"), b"two\n\xe93");
}

#[test]
fn the_hex_view_edits_the_byte_and_the_text_follows() {
    let mut scene = Scene::new("not-utf8-hex", b"\xba123456\nsecond\n");
    assert_eq!(scene.go("rY"), NOT_UTF8);
    scene.go(":mount hex<CR>10lr4lr1:w<CR>");
    assert_eq!(scene.rig.disk("f"), b"A123456\nsecond\n");
    scene.go(":umount<CR>gg0rY:w<CR>");
    assert_eq!(scene.rig.disk("f"), b"Y123456\nsecond\n");
    // Undo goes back through the text that is not UTF-8.
    scene.go("uuu");
    assert_eq!(scene.draft(), b"\xba123456\nsecond\n");
    assert_eq!(scene.go("x"), NOT_UTF8);
    scene.go("<C-r><C-r><C-r>x:w<CR>");
    assert_eq!(scene.rig.disk("f"), b"123456\nsecond\n");
}

#[test]
fn a_replacement_character_a_nul_and_a_long_text_are_edited() {
    let mut scene = Scene::new("not-utf8-real", "\u{fffd}a\0b\n".as_bytes());
    scene.go("xlx:w<CR>");
    assert_eq!(scene.rig.disk("f"), b"ab\n");
    // Reads of 64 KiB cut a character of three bytes at their ends.
    let long = "\u{20ac}".repeat(70_000);
    let mut scene = Scene::new("not-utf8-long", long.as_bytes());
    scene.go("xAz<Esc>:w<CR>");
    let expected = format!("{}z\n", "\u{20ac}".repeat(69_999));
    assert_eq!(scene.rig.disk("f"), expected.as_bytes());
}

#[test]
fn a_file_that_turns_such_under_unsaved_edits_keeps_them() {
    let mut scene = Scene::new("not-utf8-turns", b"one\ntwo\n");
    scene.go("rY");
    scene.rig.file("f", LATIN);
    // Not taken over unsaved edits, which go on and can be saved.
    scene.go(":checktime<CR>jrZ");
    assert_eq!(scene.draft(), b"Yne\nZwo\n");
    scene.go(":w<CR>");
    assert_eq!(scene.rig.disk("f"), LATIN);
    scene.go(":w mine<CR>");
    assert_eq!(scene.rig.disk("mine"), b"Yne\nZwo\n");
    scene.go(":w!<CR>");
    assert_eq!(scene.rig.disk("f"), b"Yne\nZwo\n");
    for reload in [":checktime<CR>", ":e<CR>", "x:e!<CR>"] {
        scene.go(":w!<CR>");
        scene.rig.file("f", LATIN);
        scene.go(reload);
        assert_eq!(scene.draft(), LATIN, "{reload}");
        assert_eq!(scene.go("ggx"), NOT_UTF8, "{reload}");
        // Back to the text before, to go on from.
        scene.rig.file("f", b"one\ntwo\n");
        scene.go(":e!<CR>");
        assert_eq!(scene.draft(), b"one\ntwo\n", "{reload}");
    }
}

#[test]
fn a_peer_that_makes_it_such_leaves_saved_and_unsaved_edits() {
    let long = "a".repeat(70_000);
    for text in ["one\ntwo\n".into(), format!("one\ntwo\n{long}\n")] {
        let name = format!("not-utf8-peer-{}", text.len());
        let mut scene = Scene::new(&name, text.as_bytes());
        scene.go("jrZ");
        let (host, _peer, mut tui) = client(&scene.rig);
        // The first byte of the last row of 16.
        completed(&host, &mut tui, ":mount hex<CR>G010lrf");
        let mut theirs = text.replace("two", "Zwo").into_bytes();
        theirs[(text.len() - 1) / 16 * 16] |= 0xf0;
        // The next key finds the text changed, and says how to keep it.
        let said = scene.go("x");
        assert!(said.starts_with("W12: changed in another Client"), "{said}");
        assert!(said.contains(":w NAME") && said.contains(":e!"), "{said}");
        assert!(!said.contains(":w!"), "{said}");
        let said = scene.go(":w!<CR>");
        assert_eq!(said, "Cannot overwrite: text is not valid UTF-8");
        assert_eq!(scene.rig.disk("f"), text.as_bytes());
        assert_eq!(scene.go(":w mine<CR>"), "written");
        let mine = text.replace("two", "wo");
        assert_eq!(scene.rig.disk("mine"), mine.as_bytes());
        scene.go(":e!<CR>");
        assert_eq!(scene.draft(), theirs);
        assert_eq!(scene.go("x"), NOT_UTF8);
        scene.go(":w<CR>");
        assert_eq!(scene.rig.disk("f"), theirs);
    }
}

/// Text beside a view that mended the file, in this Client or another.
fn beside(peer: bool, text: &[u8]) {
    let name = format!("not-utf8-beside-{peer}-{}", text.len());
    let mut scene = Scene::new(&name, text);
    let case = format!("{name}: {}", scene.go("x"));
    assert!(case.ends_with(NOT_UTF8), "{case}");
    let mend = "10lr4lr1:w<CR>";
    if peer {
        let (host, _editor, mut tui) = client(&scene.rig);
        completed(&host, &mut tui, &format!(":mount hex<CR>{mend}"));
    } else {
        scene.go(&format!(":vsplit<CR>:mount hex<CR>{mend}<C-w>w"));
    }
    let mended = [b"A", &text[1..]].concat();
    assert_eq!(scene.rig.disk("f"), mended, "{case}");
    let told = "W12: changed in another Client. :e! takes theirs";
    for keys in ["x", "x", "iQ", "<Esc>dd", ":s/2/3/<CR>", ":w<CR>"] {
        assert_eq!(scene.go(keys), told, "{case} {keys}");
        assert_eq!(scene.draft(), text, "{case} {keys}");
    }
    // It never writes what it shows over the mended file.
    scene.go(":w!<CR>");
    assert_eq!(scene.rig.disk("f"), mended, "{case}");
    scene.go("x");
    scene.go(":e!<CR>x:w<CR>");
    assert_eq!(scene.editor.message(), "written", "{case}");
    assert_eq!(scene.rig.disk("f"), mended[1..], "{case}");
}

#[test]
fn a_text_whose_file_is_mended_beside_it_says_so_and_how_to_load_it() {
    let long = [LATIN, "a".repeat(70_000).as_bytes(), b"\n"].concat();
    let valid_after = |text: &[u8]| {
        let mut text = text.to_vec();
        text.retain(|byte| *byte != 0xe9);
        text
    };
    for text in [LATIN, &long] {
        for peer in [false, true] {
            beside(peer, &valid_after(text));
        }
    }
}

#[test]
fn a_text_still_not_utf8_beside_an_edit_is_loaded_and_says_that() {
    let mut scene = Scene::new("not-utf8-still", LATIN);
    let (host, _editor, mut tui) = client(&scene.rig);
    completed(&host, &mut tui, ":mount hex<CR>10lr4lr1");
    let said = scene.go("x");
    assert!(said.starts_with("W12"), "{said}");
    assert_eq!(scene.go(":e!<CR>x"), NOT_UTF8);
    assert_eq!(scene.draft()[0], b'A');
}

#[test]
fn a_refusal_ends_a_macro() {
    let mut scene = Scene::new("not-utf8-macro", LATIN);
    assert_eq!(scene.go("qaxjq3@a"), NOT_UTF8);
    // The first replay ends at its x: one j was typed, none replayed.
    let frame = scene.tui.frame(80, 24).unwrap();
    assert!(frame.status.contains("2:1"), "{}", frame.status);
}
