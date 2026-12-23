//! Register policy and window motion through public engine/Client paths.
mod common;

use std::fmt::Write as _;
use std::rc::Rc;

use common::{cat, on, one, typed as engine_keys};
use reovim_client::Host;
use reovim_client::dev::Clip;
use reovim_client_api::{Key, window};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, lines, listed, opened, said, typed};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, encode, ops};

#[test]
fn nine_deletes_shift_and_the_tenth_drops_the_first() {
    let text: String = (0..12).fold(String::new(), |mut text, n| {
        writeln!(text, "line{n}").unwrap();
        text
    });
    let mut vim = on(&text);
    for _ in 0..10 {
        engine_keys(&mut vim, "dd");
    }
    for register in 1..=9 {
        let name = char::from_digit(register, 10).unwrap();
        assert_eq!(vim.stored(name), format!("line{}\n", 10 - register));
    }
    assert_eq!(vim.stored('0'), "");
    assert_eq!(vim.text(), "line10\nline11\n");
}

#[test]
fn a_small_delete_leaves_one_and_a_big_one_leaves_the_small() {
    let mut vim = on("first\none two\nlast\n");
    engine_keys(&mut vim, "yydddw");
    assert_eq!(vim.stored('0'), "first\n");
    assert_eq!(vim.stored('1'), "first\n");
    assert_eq!(vim.stored('-'), "one ");
    engine_keys(&mut vim, "dd");
    assert_eq!(vim.stored('1'), "two\n");
    assert_eq!(vim.stored('2'), "first\n");
    assert_eq!(vim.stored('-'), "one ");
    assert_eq!(vim.stored('0'), "first\n");
}

/// A search is the search Module's, so this case is over a Client
/// that has loaded it, where the engine's own cases are not.
#[test]
fn a_delete_by_search_or_star_writes_both() {
    for (n, keys) in ["d*", "2wd#", "/one<CR>ggdn"].iter().enumerate() {
        let rig = Rig::new(&format!("registers-search-{n}"));
        rig.file("file", b"one two one three\nlast\n");
        let host = rig.searching(None);
        let mut tui = opened(
            &host,
            one(Editor::new()),
            Clip::none(),
            "",
            Some("file"),
            None,
        )
        .unwrap();
        typed(&mut tui, keys);
        assert_eq!(cat(&host, "registers/1"), "one two ", "{keys}");
        assert_eq!(cat(&host, "registers/-"), "one two ", "{keys}");
        assert_eq!(lines(&mut tui)[..2], ["one three", "last"], "{keys}");
    }
}

#[test]
fn named_digit_writes_precede_shifting_and_yanks_do_not_shift() {
    let mut vim = on("one\ntwo\nthree\n");
    engine_keys(&mut vim, "dd\"1dd");
    assert_eq!(vim.stored('1'), "two\n");
    assert_eq!(vim.stored('2'), "two\n");
    let mut vim = on("one\ntwo\nthree\n");
    engine_keys(&mut vim, "dd\"add\"Add");
    assert_eq!(vim.stored('a'), "two\nthree\n");
    assert_eq!(vim.stored('1'), "three\n");
    assert_eq!(vim.stored('2'), "two\n");
    let mut vim = on("one\ntwo\nthree\n");
    engine_keys(&mut vim, "dd\"1yy");
    assert_eq!(vim.stored('1'), "two\n");
    assert_eq!(vim.stored('2'), "");
    assert_eq!(vim.stored('0'), "");
    engine_keys(&mut vim, "\"1p");
    assert_eq!(vim.text(), "two\ntwo\nthree\n");
}

#[test]
fn black_hole_and_named_small_deletes_preserve_history() {
    let mut vim = on("first\none two\nlast\n");
    engine_keys(&mut vim, "yydd\"adw\"_dd");
    assert_eq!(vim.stored('0'), "first\n");
    assert_eq!(vim.stored('1'), "first\n");
    assert_eq!(vim.stored('-'), "");
    assert_eq!(vim.stored('a'), "one ");
    assert_eq!(vim.stored('"'), "one ");
}

#[test]
fn explicit_clipboard_selection_is_named_for_automatic_registers() {
    for name in ['+', '*'] {
        let mut vim = on("first\none two\nlast\n");
        engine_keys(&mut vim, "yydd");
        engine_keys(&mut vim, &format!("\"{name}yy"));
        assert_eq!(vim.clipped(), Some(String::from("one two\n")));
        assert_eq!(vim.stored('0'), "first\n");
        engine_keys(&mut vim, &format!("\"{name}dw"));
        assert_eq!(vim.clipped(), Some(String::from("one ")));
        assert_eq!(vim.stored('-'), "");
        assert_eq!(vim.stored('1'), "first\n");
        engine_keys(&mut vim, &format!("\"{name}dd"));
        assert_eq!(vim.clipped(), Some(String::from("two\n")));
        assert_eq!(vim.stored('1'), "two\n");
        assert_eq!(vim.stored('2'), "first\n");
        assert_eq!(vim.stored('-'), "");
    }
}

#[test]
fn the_thirty_eight_cells_have_their_distinct_contents() {
    let rig = Rig::new("register-cells");
    rig.file("file", b"one\ntwo\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "yyjdd");
    let expected: Vec<String> = std::iter::once('"')
        .chain('0'..='9')
        .chain('a'..='z')
        .chain(std::iter::once('-'))
        .map(|c| c.to_string())
        .collect();
    assert_eq!(listed(&host, "/self/vim/registers"), expected);
    assert_eq!(cat(&host, "registers/0"), "one\n");
    assert_eq!(cat(&host, "registers/1"), "two\n");
    assert_eq!(cat(&host, "registers/-"), "");
}

#[test]
fn ex_dash_selects_small_register_and_a_number_counts_lines() {
    let rig = Rig::new("register-ex-dash");
    rig.file("file", b"one\ntwo\nthree\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, ":d -<CR>");
    assert_eq!(editor.text(), "two\nthree\n");
    assert_eq!(cat(&host, "registers/-"), "one\n");
    assert_eq!(cat(&host, "registers/1"), "one\n");
    for arg in ["1 1", "ab", "?", "aa"] {
        typed(&mut tui, &format!(":d {arg}<CR>"));
        assert!(said(&mut tui).starts_with("E488:"), "{arg}");
        assert_eq!(editor.text(), "two\nthree\n");
        assert_eq!(cat(&host, "registers/-"), "one\n");
    }
    typed(&mut tui, ":d 2<CR>");
    assert_eq!(editor.text(), "");
    assert_eq!(cat(&host, "registers/1"), "two\nthree\n");
}

#[test]
fn g_and_h_in_one_frame_read_the_resized_window() {
    for (height, rows, keys, expected) in [
        (24, 23, "GH", 7),
        (24, 9, "GH", 21),
        (24, 9, "GM", 25),
        (24, 9, "GL", 29),
        (10, 23, "GH", 7),
    ] {
        let rig = Rig::new(&format!("window-{rows}-{keys}"));
        let text: String = (1..=30).fold(String::new(), |mut text, n| {
            writeln!(text, "{n}").unwrap();
            text
        });
        rig.file("file", text.as_bytes());
        let host = rig.utilities();
        let editor = Editor::new();
        let mut tui = opened(
            &host,
            one(editor.clone()),
            Clip::none(),
            "",
            Some("file"),
            None,
        )
        .unwrap();
        tui.frame(80, height).unwrap();
        let ctx = host.own();
        let size =
            cell::resolve(&ctx, ROOT, "/self/dev/windows/0/size").unwrap();
        let before: window::Size =
            decode(&ops::bytes(&ctx, size).unwrap()).unwrap();
        assert_eq!(before.rows, u64::from(height - 1));
        ops::put(&ctx, size, encode(&window::Size { cols: 80, rows })).unwrap();
        let resized: window::Size =
            decode(&ops::bytes(&ctx, size).unwrap()).unwrap();
        assert_eq!(resized.rows, rows);
        let keyboard =
            cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
        let bytes = keys
            .chars()
            .flat_map(|c| Key::Char(c).code().to_le_bytes())
            .collect();
        ops::put(&ctx, keyboard, bytes).unwrap();
        tui.tick().unwrap();
        assert_eq!(editor.position().0, expected, "{rows} {keys}");
    }
}

#[test]
fn invalid_ex_delete_arguments_preserve_text_and_registers() {
    let rig = Rig::new("register-ex-invalid");
    rig.file("file", b"one\ntwo\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"ayy");
    for arg in ["1 1", "ab", "?", "aa"] {
        typed(&mut tui, &format!(":d {arg}<CR>"));
        assert!(said(&mut tui).starts_with("E488:"), "{arg}");
        assert_eq!(editor.text(), "one\ntwo\n");
        assert_eq!(cat(&host, "registers/a"), "one\n");
    }
}

#[test]
fn visual_charwise_paste_leaves_the_cursor_after_its_inserted_text() {
    let mut vim = on("one two\nthree\n");
    engine_keys(&mut vim, "yiwwviwp");
    assert_eq!(vim.text(), "one one\nthree\n");
    assert_eq!(vim.position(), (0, 6));
    assert_eq!(vim.stored('-'), "two");
    engine_keys(&mut vim, "\"-p");
    assert_eq!(vim.text(), "one onetwo\nthree\n");
    assert_eq!(vim.position(), (0, 9));
}

fn seeded_unnamed_write() -> reovim_plugin_vim::Vim {
    let mut vim = on("zero\nsmall\nsource\n");
    engine_keys(&mut vim, "\"0yyj\"-yyj\"ayy");
    assert_eq!(vim.stored('0'), "zero\n");
    assert_eq!(vim.stored('-'), "small\n");
    assert_eq!(vim.stored('a'), "source\n");
    vim
}

#[test]
fn explicit_unnamed_yank_writes_zero() {
    let mut vim = seeded_unnamed_write();
    engine_keys(&mut vim, "\"\"yy");
    assert_eq!(vim.stored('0'), "source\n");
    assert_eq!(vim.stored('-'), "small\n");
    assert_eq!(vim.stored('a'), "source\n");
}

#[test]
fn explicit_unnamed_delete_writes_zero_and_preserves_small() {
    let mut vim = seeded_unnamed_write();
    engine_keys(&mut vim, "\"\"x");
    assert_eq!(vim.stored('0'), "s");
    assert_eq!(vim.stored('-'), "small\n");
    assert_eq!(vim.stored('a'), "source\n");
    assert_eq!(vim.stored('"'), "s");
}

fn put_editor(
    name: &str,
    text: &str,
    clipboard: &str,
) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("file", text.as_bytes());
    rig.clip(clipboard.as_bytes());
    let host = rig.utilities();
    let editor = Editor::new();
    let tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    (rig, host, editor, tui)
}

#[test]
fn a_visual_clipboard_put_is_one_change_in_both_windows() {
    for (key, held, first, second) in
        [("+p", "old\n", "old\n", "hist\n"), ("*P", "keep\n", "hist\n", "")]
    {
        let (rig, host, editor, mut tui) = put_editor(
            &format!("registers-visual-clip-{key}"),
            "hist\nxkeep\nabove\nold",
            "  界\nsecond\n",
        );
        typed(&mut tui, "ddxyy<C-w>v");
        let before = "keep\nabove\nold";
        assert_eq!(editor.text(), before);
        typed(&mut tui, &format!("GV\"{key}"));
        let draft = "keep\nabove\n  界\nsecond";
        assert_eq!(editor.text(), draft);
        assert_eq!(editor.position(), (2, 2));
        assert_eq!(cat(&host, "registers/\""), held);
        assert_eq!(cat(&host, "registers/0"), "keep\n");
        assert_eq!(cat(&host, "registers/1"), first);
        assert_eq!(cat(&host, "registers/2"), second);
        assert_eq!(cat(&host, "registers/-"), "x");
        assert_eq!(rig.clipboard(), "  界\nsecond\n".as_bytes());
        let frame = lines(&mut tui);
        for (row, text) in draft.lines().enumerate() {
            let (left, right) = frame[row].split_once('│').unwrap();
            assert_eq!(left.trim_end(), text);
            assert_eq!(right.trim_end(), text);
        }
        typed(&mut tui, "p");
        assert_eq!(editor.text(), format!("keep\nabove\n  界\n{held}second"));
        typed(&mut tui, "u");
        assert_eq!(editor.text(), draft);
        typed(&mut tui, "u");
        assert_eq!(editor.text(), before);
        typed(&mut tui, "<C-r>");
        assert_eq!(editor.text(), draft);
        common::completed(&host, &mut tui, ":w<CR>");
        assert_eq!(rig.disk("file"), format!("{draft}\n").as_bytes());
    }
}

#[test]
fn a_clipboard_reply_remembers_capital_p_over_characters_and_blocks() {
    for (selection, expected) in
        [("v", "abc\nxyef\nghi\n"), ("<C-v>j", "abc\nxyef\nxyhi\n")]
    {
        let (rig, host, editor, mut tui) = put_editor(
            &format!("registers-visual-{selection}"),
            "hist\nxabc\ndef\nghi\n",
            "xy",
        );
        typed(&mut tui, &format!("ddxylj{selection}\"+P"));
        assert_eq!(editor.text(), expected);
        assert_eq!(editor.position(), (1, 1));
        assert_eq!(cat(&host, "registers/\""), "a");
        assert_eq!(cat(&host, "registers/1"), "hist\n");
        assert_eq!(cat(&host, "registers/-"), "x");
        assert_eq!(rig.clipboard(), b"xy");
        typed(&mut tui, "u");
        assert_eq!(editor.text(), "abc\ndef\nghi\n");
    }
}

#[test]
fn a_single_blank_clipboard_line_replaces_the_file_and_writes_once() {
    let (rig, host, editor, mut tui) =
        put_editor("registers-one-blank-line", "old", "\n");
    typed(&mut tui, "V\"+p");
    assert_eq!(editor.text(), "\n");
    assert_eq!(cat(&host, "registers/\""), "old\n");
    typed(&mut tui, "p");
    assert_eq!(editor.text(), "\nold\n");
    typed(&mut tui, "uu");
    assert_eq!(editor.text(), "old");
    typed(&mut tui, "<C-r>");
    assert_eq!(editor.text(), "\n");
    common::completed(&host, &mut tui, ":w<CR>");
    assert_eq!(rig.disk("file"), b"\n");
}

#[test]
fn undo_and_redo_of_a_clipboard_put_keep_the_visual_anchor() {
    let (_rig, _host, editor, mut tui) = put_editor(
        "registers-undo-clipboard",
        "above\nA\nold",
        "A\nnew\nlast\n",
    );
    typed(&mut tui, "2GVj\"+P");
    assert_eq!(editor.text(), "above\nA\nnew\nlast");
    assert_eq!(editor.position(), (1, 0));
    typed(&mut tui, "u");
    assert_eq!(editor.text(), "above\nA\nold");
    assert_eq!(editor.position(), (1, 0));
    typed(&mut tui, "<C-r>");
    assert_eq!(editor.text(), "above\nA\nnew\nlast");
    assert_eq!(editor.position(), (1, 0));
    typed(&mut tui, "uggrx<C-r>");
    assert_eq!(editor.text(), "xbove\nA\nold");
    assert_eq!(editor.position(), (0, 0));
}

#[test]
fn an_equal_visual_put_still_has_its_own_undo_step() {
    let original = "abc\nnew\nold\nnew\nold";
    let changed = "xbc\nnew\nold\nnew\nold";
    let (_rig, _host, editor, mut tui) =
        put_editor("registers-equal-put", original, "");
    typed(&mut tui, "rx2G2yyGVkP");
    assert_eq!(editor.text(), changed);
    assert_eq!(editor.position(), (3, 0));
    for (keys, text, row) in [
        ("u", changed, 4),
        ("u", original, 0),
        ("<C-r>", changed, 0),
        ("<C-r>", changed, 4),
        ("u", changed, 4),
        ("gg0rZ", "Zbc\nnew\nold\nnew\nold", 0),
        ("u", changed, 0),
        ("u", original, 0),
    ] {
        typed(&mut tui, keys);
        assert_eq!(editor.text(), text);
        assert_eq!(editor.position(), (row, 0));
    }
}

#[test]
fn a_put_after_redo_uses_the_line_where_visual_began() {
    let original = "abc\nnew\nup\nabc\nold\n";
    let pasted = "abc\nnew\nup\nabc\nnew\n";
    for (key, last) in [('p', "old"), ('P', "new")] {
        let (rig, host, editor, mut tui) =
            put_editor(&format!("visual-after-redo-{key}"), original, "");
        typed(&mut tui, &format!("2yyGllVko{key}"));
        assert_eq!(editor.position(), (3, 0));
        typed(&mut tui, "u");
        assert_eq!(editor.text(), original);
        assert_eq!(editor.position(), (4, 2));
        typed(&mut tui, "<C-r>");
        assert_eq!(editor.text(), pasted);
        assert_eq!(editor.position(), (4, 2));
        assert_eq!(cat(&host, "registers/\""), format!("abc\n{last}\n"));
        typed(&mut tui, "p");
        let written = format!("{pasted}abc\n{last}\n");
        assert_eq!(editor.text(), written);
        common::completed(&host, &mut tui, ":w<CR>");
        assert_eq!(rig.disk("file"), written.as_bytes());
    }
}

#[test]
fn two_undos_cross_a_word_selected_from_the_middle() {
    let original = "ONE middle end\n";
    for keys in ["viwp", "viwoP", "viwP", "viwop"] {
        let (_rig, _host, editor, mut tui) =
            put_editor(&format!("visual-word-{keys}"), original, "");
        typed(&mut tui, &format!("yiwwll{keys}p"));
        typed(&mut tui, "u");
        assert_eq!(editor.text(), "ONE ONE end\n");
        typed(&mut tui, "u");
        assert_eq!(editor.text(), original);
        assert_eq!(editor.position(), (0, 6));
        typed(&mut tui, "<C-r>");
        assert_eq!(editor.text(), "ONE ONE end\n");
        assert_eq!(editor.position(), (0, 6));
    }
}

#[test]
fn a_clipboard_put_over_a_block_returns_to_the_start_on_undo() {
    let original = "abc\ndef\nghi\n";
    let pasted = "abc\n界éef\n界éhi\n";
    for (key, held) in [("+p", "d\ng"), ("*P", "a")] {
        let (rig, host, editor, mut tui) =
            put_editor(&format!("block-clipboard-{key}"), original, "界é");
        typed(&mut tui, &format!("ylj<C-v>j\"{key}"));
        assert_eq!(editor.text(), pasted);
        assert_eq!(editor.position(), (1, 1));
        assert_eq!(cat(&host, "registers/\""), held);
        typed(&mut tui, "puu");
        assert_eq!(editor.text(), original);
        assert_eq!(editor.position(), (1, 0));
        typed(&mut tui, "<C-r>");
        assert_eq!(editor.text(), pasted);
        assert_eq!(editor.position(), (1, 0));
        assert_eq!(rig.clipboard(), "界é".as_bytes());
    }
}

#[test]
fn a_block_put_after_redo_starts_below_the_wide_character() {
    let wide = "界éZ\nabcdef\nghijkl\nmnopqr\n";
    for (name, original, keys, held, written) in [
        (
            "back",
            wide,
            "y2l3G2l<C-v>kp",
            "c\ni",
            "界éZ\nab界édef\ngh界céjkl\nmnopiqr\n",
        ),
        (
            "corner",
            wide,
            "y2l3G3l<C-v>khp",
            "cd\nij",
            "界éZ\nab界éef\ngh界cdékl\nmnopijqr\n",
        ),
        (
            "clipboard",
            "hist\nxabc\ndefgh\nghiab\n",
            "ddxyl3Gll<C-v>k\"+p",
            "f\ni",
            "abc\nde界égh\ngh界féab\n    i\n",
        ),
    ] {
        let (rig, host, editor, mut tui) =
            put_editor(&format!("wide-block-{name}"), original, "界é");
        typed(&mut tui, keys);
        typed(&mut tui, "u<C-r>");
        assert_eq!(editor.position(), (2, 2));
        assert_eq!(cat(&host, "registers/\""), held);
        typed(&mut tui, "p");
        assert_eq!(editor.position(), (2, 3));
        assert_eq!(editor.text(), written);
        common::completed(&host, &mut tui, ":w<CR>");
        assert_eq!(rig.disk("file"), written.as_bytes());
        assert_eq!(rig.clipboard(), "界é".as_bytes());
    }
}

#[test]
fn replacing_a_block_keeps_each_row_where_its_selection_began() {
    let original = "c\ni\ngh界éjkl\nmnopqr\n";
    let pasted = "c\ni\ngh界cjkl\nmnopir\n";
    for key in ["p", "P"] {
        let (rig, host, editor, mut tui) =
            put_editor(&format!("block-over-{key}"), original, "");
        typed(&mut tui, &format!("<C-v>jy3G0lll<C-v>j{key}"));
        assert_eq!(editor.text(), pasted);
        common::completed(&host, &mut tui, ":w<CR>");
        assert_eq!(rig.disk("file"), pasted.as_bytes());
        typed(&mut tui, "u");
        assert_eq!(editor.text(), original);
    }
}

#[test]
fn one_undo_of_a_counted_block_put_restores_the_literal_tab() {
    let original = "c\ni\ngh界éjkl\nmn\tXYZ\n";
    let pasted = "c\ni\ngh界ccéjkl\nmn  ii    XYZ\n";
    for keys in ["ll2p", "lll2P"] {
        let (_rig, host, editor, mut tui) =
            put_editor(&format!("tab-put-{keys}"), original, "");
        typed(&mut tui, &format!("<C-v>jy3G0{keys}"));
        assert_eq!(editor.text(), pasted);
        assert_eq!(editor.position(), (2, 3));
        assert_eq!(cat(&host, "registers/\""), "c\ni");
        typed(&mut tui, "u");
        assert_eq!(editor.text(), original);
        typed(&mut tui, "<C-r>");
        assert_eq!(editor.text(), pasted);
    }
}
