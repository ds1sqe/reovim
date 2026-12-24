//! Read points through `goto`, startup locators, `:edit` and `gF`.
//!
//! The locator is the view's, not the app's and not the tree's: text
//! reads the forms of `reference::place`, a span being selected, and
//! anything else is another domain's, which it says it cannot read.

mod common;

use std::fmt::Write as _;
use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip, Table, Want};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, listed, opened, said, typed};

/// Twenty lines of seven bytes each, so a column past the fourth is
/// on every one of them.
fn twenty() -> Vec<u8> {
    let written = |mut out: String, n: u32| {
        let _ = writeln!(out, "line-{n:02}");
        out
    };
    (1..=20).fold(String::new(), written).into_bytes()
}

/// Vim for every want alike: no case here opens a region of another
/// shape.
fn table() -> Table {
    let vim = Editor::new();
    Box::new(move |want| match want {
        Want::Named("vim") | Want::Cell => {
            Some((String::from("vim"), vim.booted()))
        }
        _ => None,
    })
}

/// An editor over `README.md`, beside `other.md` for a second door and
/// a file whose own name holds a colon.
fn over(test: &str) -> (Rig, Tui, Rc<Host>) {
    let rig = Rig::new(test);
    rig.file("README.md", &twenty());
    // Line 2 is indented: a bare LINE lands on its first non-blank
    // and a LINE:COL on the column it names.
    rig.file("other.md", b"one\n  two\nthree\n");
    rig.file("a:b", b"colon\n");
    let host = rig.utilities();
    let tui = opened(&host, table(), Clip::none(), "", Some("README.md"), None)
        .unwrap();
    (rig, tui, host)
}

/// Where the cursor stands, in the grammar `point` spells: the one
/// reading of a landing this minor has, and the one the person gets.
fn at(tui: &mut Tui) -> String {
    typed(tui, ":point -c<CR>");
    said(tui)
}

#[test]
fn goto_lands_on_a_line_and_a_column() {
    let (_rig, mut tui, host) = over("locator-goto");
    typed(&mut tui, ":goto 12<CR>");
    assert_eq!(at(&mut tui), "/README.md:12:1");

    typed(&mut tui, ":goto 12:5<CR>");
    assert_eq!(at(&mut tui), "/README.md:12:5");

    // A span of lines enters Visual linewise, one of columns charwise.
    typed(&mut tui, ":goto 12-14<CR>");
    assert_eq!(common::cat(&host, "mode"), "visual line\n");
    assert_eq!(at(&mut tui), "/README.md:12-14");
    typed(&mut tui, ":goto 12:5-14:3<CR>");
    assert_eq!(common::cat(&host, "mode"), "visual\n");
    assert_eq!(at(&mut tui), "/README.md:12.5-14.3");

    // Past the end is the last line, as `+N` is, and past a line's
    // end is its last char; the column landed on is the one wanted
    // from then on, as `begin` leaves it.
    typed(&mut tui, ":goto 99<CR>");
    assert_eq!(at(&mut tui), "/README.md:20:1");
    typed(&mut tui, ":goto 12:99<CR>");
    assert_eq!(at(&mut tui), "/README.md:12:7");
    typed(&mut tui, ":goto 12:5<CR>");
    typed(&mut tui, "j");
    assert_eq!(at(&mut tui), "/README.md:13:5");

    // The locator command is discoverable through the same bin.
    assert!(listed(&host, "/self/vim/bin").iter().any(|n| n == "goto"));
}

#[test]
fn an_unread_locator_is_said_and_moves_nothing() {
    let (_rig, mut tui, _host) = over("locator-unread");
    typed(&mut tui, "11G4l");
    typed(&mut tui, ":goto px12,34<CR>");
    assert_eq!(said(&mut tui), "E: invalid locator: px12,34");
    assert_eq!(at(&mut tui), "/README.md:11:5", "the cursor where it was");

    // Half a locator is no locator: the second end is read too.
    typed(&mut tui, ":goto 12-zz<CR>");
    assert_eq!(said(&mut tui), "E: invalid locator: 12-zz");
    assert_eq!(at(&mut tui), "/README.md:11:5");
}

#[test]
fn a_landing_is_a_jump() {
    let (_rig, mut tui, _host) = over("locator-jump");
    typed(&mut tui, "3G");
    typed(&mut tui, ":goto 12<CR>");
    assert_eq!(at(&mut tui), "/README.md:12:1");

    typed(&mut tui, "``");
    assert_eq!(at(&mut tui), "/README.md:3:1", "back where it left");
    typed(&mut tui, "``");
    assert_eq!(at(&mut tui), "/README.md:12:1");
}

#[test]
fn edit_splits_a_locator_once() {
    let (_rig, mut tui, _host) = over("locator-edit");
    typed(&mut tui, ":e other.md:2<CR>");
    assert_eq!(at(&mut tui), "/other.md:2:3", "the first non-blank");

    // A file whose own name holds the colon wins over the split.
    typed(&mut tui, ":e a:b<CR>");
    assert_eq!(at(&mut tui), "/a:b:1:1");

    // The file opens whatever the rest says; the rest is the view's
    // to refuse.
    typed(&mut tui, ":e README.md:px1<CR>");
    assert_eq!(said(&mut tui), "E: invalid locator: px1");
    assert_eq!(at(&mut tui), "/README.md:1:1");

    // The file already shown is not opened again; its locator lands
    // all the same.
    typed(&mut tui, ":e README.md:12<CR>");
    assert_eq!(at(&mut tui), "/README.md:12:1");

    // A name no file holds either whole or split is the new file it
    // asks for, colon and all, as `:e` always made one.
    typed(&mut tui, ":e new:file<CR>");
    assert_eq!(said(&mut tui), "\"new:file\" [New]");
}

/// `gF`, which no name here may spell: Rust wants a lower-case one.
#[test]
fn g_f_opens_what_is_under_the_cursor() {
    let (_rig, mut tui, _host) = over("locator-gf");
    typed(&mut tui, "ggOother.md:2:1<Esc>0");
    typed(&mut tui, "gF");
    assert_eq!(at(&mut tui), "/other.md:2:1", "the column, not the text");

    // Nothing under the cursor is nvim's own E446.
    typed(&mut tui, "Go<Esc>");
    typed(&mut tui, "gF");
    assert_eq!(said(&mut tui), "E446: No file name under cursor");
}

/// In a selection the text selected is the name, as in Neovim, and `gd`
/// follows what is under the cursor.
#[test]
fn a_selection_names_the_file_to_open() {
    let (rig, mut tui, host) = over("locator-selected");
    rig.file("a b", &twenty());
    typed(&mut tui, "ggOa b:3 c<Esc>0");
    typed(&mut tui, "vllgF");
    assert_eq!(at(&mut tui), "/a b:3:1", "with the line behind it");
    assert_eq!(common::cat(&host, "mode"), "normal\n");
    typed(&mut tui, "<C-o>f3lvlgF");
    assert_eq!(said(&mut tui), "E447: Can't find file \" c\" in path");
    assert_eq!(common::cat(&host, "mode"), "normal\n");
    typed(&mut tui, "VjgF");
    assert_eq!(common::cat(&host, "mode"), "visual line\n");
    typed(&mut tui, "<Esc>ggO<Esc>VgF");
    assert_eq!(said(&mut tui), "E446: No file name under cursor");
    typed(&mut tui, "ggOother.md:2:1<Esc>0vlgd");
    assert_eq!(at(&mut tui), "/other.md:2:1");
    assert_eq!(common::cat(&host, "mode"), "normal\n");
    for place in ["12.3-14.2", "12.3-5", "12-14", "12:3"] {
        typed(&mut tui, ":e! README.md<CR>");
        typed(&mut tui, &format!("ggOa b:{place} c<Esc>0vllgF"));
        assert_eq!(at(&mut tui), format!("/a b:{place}"));
    }
    for line in ["|a b:12|", "|a b:12:9:14", "|a b:12?", "|a b:12x"] {
        typed(&mut tui, &format!(":e! README.md<CR>ggO{line}<Esc>0lvllgF"));
        assert_eq!(at(&mut tui), "/a b:12:1", "{line}");
    }
}

#[test]
fn the_ask_carries_the_locator() {
    let rig = Rig::new("locator-ask");
    rig.file("README.md", &twenty());
    let host = rig.utilities();
    // What the app leaves behind it: the path it split off, and the
    // rest, which it never read.
    let dev = dev::boot(
        &host,
        table(),
        Clip::none(),
        "",
        Some("README.md"),
        None,
        "12",
    )
    .unwrap();
    let plugin = reovim_plugin_minibuffer::boot();
    host.load("minibuffer", plugin.module, plugin.drivers).unwrap();
    let mut tui = Tui::open(host, dev).unwrap();
    assert_eq!(frame(&mut tui).cursor.0, 11, "the first frame at line 12");
    assert_eq!(at(&mut tui), "/README.md:12:1");
}

#[test]
fn plain_references_use_the_source_directory_then_cwd_in_any_file() {
    let rig = Rig::new("locator-plain");
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/source.rs", b"`note:2:2`.\nroot:3.\n[no](note)\n");
    rig.file("sub/note", b"s1\ns2\n");
    rig.file("note", b"wrong\n");
    rig.file("root", b"r1\nr2\nr3\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("sub/source.rs"), None)
            .unwrap();
    typed(&mut tui, "gd");
    assert_eq!(at(&mut tui), "/sub/note:2:2");
    typed(&mut tui, "<C-o>jgd");
    assert_eq!(at(&mut tui), "/root:3:1");
    typed(&mut tui, "<C-o>jlgd");
    assert_eq!(said(&mut tui), "Nothing to go to");
    assert_eq!(at(&mut tui), "/sub/source.rs:3:2");
}

#[test]
fn home_line_ranges_select_the_same_lines_from_each_editor_door() {
    let rig = Rig::new("locator-home-range");
    std::fs::create_dir(rig.dir().join("home")).unwrap();
    rig.file("home/file.md", &twenty());
    rig.file("read", b"~/file.md:3-5.\n");
    let host = rig.utilities();
    let editor = Editor::new();
    editor.set_home_directory(Some("/home".into()));
    let mut tui = opened(
        &host,
        common::one(editor),
        Clip::none(),
        "",
        Some("read"),
        None,
    )
    .unwrap();
    for keys in [":e ~/file.md:3-5<CR>", "gd", "gF"] {
        typed(&mut tui, keys);
        assert_eq!(common::cat(&host, "mode"), "visual line\n", "{keys}");
        assert_eq!(common::cat(&host, "point").trim(), "~/file.md:3-5");
        assert_eq!(at(&mut tui), "~/file.md:3-5", "{keys}");
        typed(&mut tui, ":e read<CR>");
    }
}

#[test]
fn markdown_links_jump_between_files_and_headings_without_a_parser() {
    let rig = Rig::new("locator-links");
    std::fs::create_dir(rig.dir().join("dir")).unwrap();
    rig.file("dir/a.markdown", b"[lab][REF]\n[ref]: b.md#b-1\n");
    rig.file("dir/b.md", b"# B!\n# B\n[here](#local)\n# Local\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("dir/a.markdown"), None)
            .unwrap();
    typed(&mut tui, "$gd");
    assert_eq!(at(&mut tui), "/dir/b.md:2:1");
    typed(&mut tui, "jlgF");
    assert_eq!(at(&mut tui), "/dir/b.md:4:1");
    typed(&mut tui, "<C-o>");
    assert_eq!(at(&mut tui), "/dir/b.md:3:2");
    typed(&mut tui, "<C-o>");
    assert_eq!(at(&mut tui), "/dir/a.markdown:1:10");
    typed(&mut tui, "<Tab><Tab>");
    assert_eq!(at(&mut tui), "/dir/b.md:4:1");
    typed(&mut tui, ":e dir/b.md#b-1<CR>");
    assert_eq!(at(&mut tui), "/dir/b.md:2:1");
}

#[test]
fn failed_document_moves_preserve_buffer_cursor_and_jump_history() {
    let rig = Rig::new("locator-misses");
    let text = concat!(
        "[x](missing.md)\n[y](b.md#absent)\n[z](b.md#absent)\n",
        "https://site.io\nword\nabsent.txt\n",
    );
    rig.file("a.md", text.as_bytes());
    rig.file("b.md", b"# Present\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("a.md"), None).unwrap();
    let buffers = listed(&host, "/self/dev/buffers");
    for (key, message) in [
        ("gF", "E447: Can't find file \"missing.md\" in path"),
        ("gd", "Heading not found: #absent"),
        ("gF", "Heading not found: #absent"),
        ("gd", "Web link: https://site.io"),
        ("gd", "Nothing to go to"),
        ("gd", "E447: Can't find file \"absent.txt\" in path"),
    ] {
        let before = common::cat(&host, "point");
        let jumps = common::cat(&host, "jumps");
        typed(&mut tui, key);
        assert_eq!(said(&mut tui), message);
        assert_eq!(common::cat(&host, "point"), before);
        assert_eq!(common::cat(&host, "jumps"), jumps);
        assert_eq!(listed(&host, "/self/dev/buffers"), buffers);
        typed(&mut tui, "j");
    }
    assert!(!rig.dir().join("missing.md").exists());
    typed(&mut tui, "gF");
    assert_eq!(said(&mut tui), "\"absent.txt\" [New]");
}

#[test]
fn file_at_cursor_reports_the_whole_web_link_and_creates_no_buffer() {
    let rig = Rig::new("locator-web");
    rig.file("urls", b"http://site.io/a?q=1&b=2\nhttps://site.io/b\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("urls"), None).unwrap();
    let buffers = listed(&host, "/self/dev/buffers");
    for (keys, url) in
        [("$gF", "http://site.io/a?q=1&b=2"), ("j0gF", "https://site.io/b")]
    {
        typed(&mut tui, keys);
        assert_eq!(said(&mut tui), format!("Web link: {url}"));
        assert_eq!(listed(&host, "/self/dev/buffers"), buffers);
    }
}

#[test]
fn edit_opens_the_file_even_when_its_heading_is_missing() {
    let (_rig, mut tui, _host) = over("locator-edit-missing-heading");
    typed(&mut tui, ":e other.md#missing<CR>");
    assert_eq!(said(&mut tui), "Heading not found: #missing");
    assert_eq!(at(&mut tui), "/other.md:1:1");
}

/// A tab and characters of two and three bytes stand before the place.
#[test]
fn every_form_opens_its_place_from_each_editor_door() {
    let rig = Rig::new("locator-forms");
    rig.file("a.rs", "\té漢 word abc\n".repeat(20).as_bytes());
    rig.file("read", b"\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("read"), None).unwrap();
    for (reference, place, mode) in [
        ("a.rs:12", "12:2", "normal\n"),
        ("a.rs:12:9", "12:9", "normal\n"),
        ("a.rs:12-14", "12-14", "visual line\n"),
        ("a.rs:12.9-11", "12.9-11", "visual\n"),
        ("a.rs:12.9-14.2", "12.9-14.2", "visual\n"),
        ("a.rs:12.4-6", "12.4-4", "visual\n"),
        ("a.rs:12.8-16", "12.8-16", "visual\n"),
        ("a.rs:12.8-99", "12.8-15", "visual\n"),
        ("a.rs:12:9: error: b/c", "12:9", "normal\n"),
        ("a.rs:12:let x", "12:2", "normal\n"),
        ("a.rs:12:9-14", "12:9", "normal\n"),
        ("a.rs:12-14:3", "12:2", "normal\n"),
        ("a.rs:12.9-11.", "12.9-11", "visual\n"),
        ("`a.rs:12:9`,", "12:9", "normal\n"),
        ("(a.rs:12-14)", "12-14", "visual line\n"),
        ("--> a.rs:12:9", "12:9", "normal\n"),
    ] {
        rig.file("read", reference.as_bytes());
        let under = if reference.starts_with('-') { "w" } else { "" };
        let locator = reference.split_once(':').unwrap().1;
        for keys in [
            format!(":e {reference}<CR>"),
            format!(":split {reference}<CR>"),
            format!(":tabnew {reference}<CR>"),
            format!(":e read<CR>gg0{under}gF"),
            format!(":e read<CR>gg0{under}gd"),
            format!(":e a.rs<CR>:goto {locator}<CR>"),
        ] {
            typed(&mut tui, ":e! read<CR>");
            typed(&mut tui, &keys);
            assert_eq!(common::cat(&host, "mode"), mode, "{keys}");
            assert_eq!(at(&mut tui), format!("/a.rs:{place}"), "{keys}");
        }
        typed(&mut tui, ":tabonly<CR>:only<CR>");
    }
}

/// Another program opens a line of the file that shows a selection.
#[test]
fn a_line_opened_over_a_selection_ends_it() {
    use reovim_sdk::dynamic::Value;
    let (_rig, mut tui, host) = over("locator-over");
    typed(&mut tui, ":e README.md:12-14<CR>");
    let path = Value::Utf8("README.md:17".into());
    common::command(&host.own(), "edit", vec![("path", path)]);
    assert_eq!(common::cat(&host, "mode"), "normal\n");
    assert_eq!(common::cat(&host, "point"), "/README.md:17\n");
    typed(&mut tui, "gv");
    assert_eq!(at(&mut tui), "/README.md:12-14");
}

/// The file opens, and its view says what it cannot read.
#[test]
fn a_place_that_is_none_makes_no_new_file() {
    let (_rig, mut tui, _host) = over("locator-none");
    for place in ["12:9:14", "12.9-14:2", "zz:3"] {
        let unread = format!("E: invalid locator: {place}");
        for command in ["e", "split", "tabnew"] {
            typed(&mut tui, ":e other.md<CR>");
            typed(&mut tui, &format!(":{command} README.md:{place}<CR>"));
            assert_eq!(said(&mut tui), unread, "{command}");
            assert_eq!(at(&mut tui), "/README.md:1:1", "{command}");
        }
    }
}

#[test]
fn a_file_whose_name_reads_as_a_reference_opens_as_itself() {
    let rig = Rig::new("locator-names");
    for name in ["a.rs", "a.rs:12", "(a.rs:3)", "[id].rs", "d:x.rs"] {
        rig.file(name, &twenty());
    }
    let host = rig.utilities();
    let mut tui = opened(&host, table(), Clip::none(), "", None, None).unwrap();
    for (name, place) in [
        ("a.rs:12", "/a.rs:12:1:1"),
        ("(a.rs:3)", "/(a.rs:3):1:1"),
        ("[id].rs:4:2", "/[id].rs:4:2"),
        ("d:x.rs:5", "/d:x.rs:5:1"),
        ("(a.rs:6)", "/a.rs:6:1"),
    ] {
        typed(&mut tui, &format!(":e {name}<CR>"));
        assert_eq!(at(&mut tui), place, "{name}");
    }
}

/// `gd` looks beside the file first. `gF` keeps to where the editor
/// stands and looks beside the file for what is not there.
#[test]
fn g_f_finds_a_file_beside_the_one_that_names_it() {
    let rig = Rig::new("locator-beside");
    std::fs::create_dir(rig.dir().join("sub")).unwrap();
    rig.file("sub/read", b"here:2\nboth:2\n");
    for name in ["sub/here", "sub/both", "both"] {
        rig.file(name, b"1\n2\n");
    }
    let host = rig.utilities();
    let mut tui =
        opened(&host, table(), Clip::none(), "", Some("sub/read"), None)
            .unwrap();
    for (keys, place) in [
        ("gggF", "/sub/here:2:1"),
        ("ggjgF", "/both:2:1"),
        ("ggjgd", "/sub/both:2:1"),
    ] {
        typed(&mut tui, keys);
        assert_eq!(at(&mut tui), place, "{keys}");
        typed(&mut tui, ":e sub/read<CR>");
    }
}

/// What the app leaves for the files after the first one.
#[test]
fn a_place_for_a_file_waits_until_it_is_shown_once() {
    let rig = Rig::new("locator-waits");
    rig.file("README.md", &twenty());
    rig.file("other", &twenty());
    let host = rig.utilities();
    let editor = Editor::new();
    let root = "/module/fs/root/other";
    let other =
        reovim_sdk::cell::resolve(&host.own(), reovim_sdk::walk::ROOT, root);
    editor.open_at(other.unwrap(), "12-14");
    let table = common::one(editor);
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("README.md"), None)
            .unwrap();
    assert_eq!(at(&mut tui), "/README.md:1:1");
    typed(&mut tui, ":e other<CR>");
    assert_eq!(at(&mut tui), "/other:12-14");
    typed(&mut tui, "<Esc>5G:e README.md<CR>:e other<CR>");
    assert_eq!(at(&mut tui), "/other:5:1", "where it was left");
}
