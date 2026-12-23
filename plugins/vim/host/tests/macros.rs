//! Macro journeys through the real Client and draft authority.
mod common;

use common::{cat, one};
use reovim_client::dev::Clip;
use reovim_client_api::{Key, keyboard};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, lines, opened, said, typed};
use reovim_sdk::walk::ROOT;
use reovim_sdk::{cell, decode, ops};

#[test]
fn recording_and_append_are_visible_without_changing_unnamed() {
    let rig = Rig::new("macro-recording");
    rig.file("file", b"abcdef\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "qa");
    assert_eq!(cat(&host, "recording"), "a\n");
    assert!(said(&mut tui).contains("recording @a"));
    typed(&mut tui, "xq");
    assert_eq!(cat(&host, "recording"), "");
    assert_eq!(cat(&host, "registers/a"), "x");
    typed(&mut tui, "qAlq");
    assert_eq!(cat(&host, "registers/a"), "xl");
    assert_eq!(cat(&host, "registers/\""), "a");
}

/// A terminal that reads Esc and the ending `q` at once sends one Alt:
/// the `q` is not in the macro, the Esc is.
#[test]
fn an_escape_read_with_the_ending_q_stays_in_the_macro() {
    let rig = Rig::new("macro-alt-q");
    rig.file("file", b"abc\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "qaiX<M-q>");
    assert_eq!(cat(&host, "recording"), "");
    assert_eq!(cat(&host, "registers/a"), "iX\u{1b}");
    typed(&mut tui, "@ax");
    assert_eq!(lines(&mut tui)[0], "Xabc");
}

#[test]
fn replay_never_writes_keyboard_events() {
    let rig = Rig::new("macro-stream");
    rig.file("file", b"abcdef\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "qaxq");
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    typed(&mut tui, "@a");
    for key in [Key::Char('@'), Key::Char('a')] {
        let bytes = ops::read(&ctx, h, 0, 4096).unwrap();
        let press: keyboard::Press = decode(&bytes).unwrap();
        assert_eq!(Key::of(press.key), Some(key));
    }
    assert_eq!(ops::read(&ctx, h, 0, 4096), Err(Error::Busy));
    assert_eq!(lines(&mut tui)[..1], ["cdef"]);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn a_recursive_run_stops_and_the_next_typed_key_works() {
    let rig = Rig::new("macro-budget");
    rig.file("file", b"lh@a\nabcdef\n");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"ayyj@a");
    assert_eq!(said(&mut tui), "@: stopped after 100000 keys");
    typed(&mut tui, "x");
    assert_eq!(lines(&mut tui)[..2], ["lh@a", "bcdef"]);
}

#[test]
fn nested_replay_writes_changed_bytes_to_disk() {
    let rig = Rig::new("macro-nested-save");
    rig.file("file", b":w\n@c\n@b\nold\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "\"cyyj\"byyj\"ayyjA!<Esc>@a");
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("file"), b":w\n@c\n@b\nold!\n");
}

#[test]
fn first_edit_after_motion_and_dot_belongs_to_the_run() {
    let rig = Rig::new("macro-undo-dot");
    rig.file("file", b"jx.\nabcdef\nghijkl\n");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"ayyjx@a");
    assert_eq!(lines(&mut tui)[..3], ["jx.", "bcdef", "ijkl"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], ["jx.", "bcdef", "ghijkl"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], ["jx.", "abcdef", "ghijkl"]);
}

#[test]
fn ex_driver_edits_keep_the_macro_revision() {
    let rig = Rig::new("macro-ex-undo");
    rig.file("file", b":s/a/x/\n:s/b/y/\naabb\n");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"a2yyjj@a");
    assert_eq!(lines(&mut tui)[..3], [":s/a/x/", ":s/b/y/", "xayb"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], [":s/a/x/", ":s/b/y/", "aabb"]);
}

#[test]
fn clipboard_completion_keeps_the_macro_revision() {
    let rig = Rig::new("macro-clip-undo");
    rig.file("file", b"x\"+px\nabcdef\n");
    rig.clip(b"Q");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"ayyj@a");
    assert_eq!(lines(&mut tui)[..2], ["x\"+px", "bcdef"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..2], ["x\"+px", "abcdef"]);
}

#[test]
fn a_run_crosses_a_buffer_and_starts_its_own_undo_step() {
    let rig = Rig::new("macro-swap-undo");
    rig.file("file", b"x:e! other\nx\n");
    rig.file("other", b"abc\n");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"a2yy@a");
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..1], ["abc"]);
    typed(&mut tui, "u");
    assert_eq!(said(&mut tui), "Already at oldest change");
}

#[test]
fn switching_at_the_budget_keeps_the_diagnostic_and_drops_the_tail() {
    let rig = Rig::new("macro-swap-budget");
    // 99,991 no-op zeros followed by nine keys in ':e other\r'.
    let macro_text = format!("{}:e other\nx", "0".repeat(99_991));
    rig.file("file", format!("{macro_text}\n").as_bytes());
    rig.file("other", b"abc\n");
    let mut tui = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"a2yy@a");
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..1], ["abc"]);
    assert_eq!(said(&mut tui), "@: stopped after 100000 keys");
    typed(&mut tui, "x");
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
}

#[test]
fn a_bell_drops_replay_but_preserves_typed_keys_in_one_frame() {
    let rig = Rig::new("macro-typed-bell");
    rig.file("file", b"hx\nabcdef\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "\"ayiwj");
    let ctx = host.own();
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes =
        "@ax".chars().flat_map(|c| Key::Char(c).code().to_le_bytes()).collect();
    ops::put(&ctx, keyboard, bytes).unwrap();
    tui.tick().unwrap();
    assert_eq!(lines(&mut tui)[..2], ["hx", "bcdef"]);
}

/// `keys` on two paragraphs leave `mode`, and an `x` after them leaves
/// the text `after`.
fn stopped(name: &str, keys: &str, mode: &str, after: [&str; 3]) {
    let rig = Rig::new(name);
    rig.file("file", b"ab cd\n\nef gh\n\n\n");
    let host = rig.utilities();
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, keys);
    assert_eq!(cat(&host, "mode"), mode, "{keys}");
    typed(&mut tui, "x");
    assert_eq!(lines(&mut tui)[..3], after, "{keys}");
}

#[test]
fn a_dot_a_bell_stops_ends_its_selection() {
    // The typed `>` indents, the one `.` would type never comes.
    let once = ["ab cd", "", "ef gh"];
    for (keys, after) in [
        ("ggVj9ap>gg.", ["        ab cd", "", "        ef gh"]),
        // It moved before it rang: typed again, it rings again.
        ("ggv9e~gg0.", ["AB CD", "", "EF GH"]),
        // Refused only where it is typed again.
        ("2GVk>gg.", once),
        ("3Gvfg>gg.", ["ab c", "", "        ef gh"]),
    ] {
        stopped("macro-dot-bell", keys, "normal\n", after);
    }
    // What was refused at first is not typed again.
    let twice = ["        ab cd", "", "ef gh"];
    for keys in ["ggVk>.", "ggvfz>.", "gg<C-v>9h>.", "ggvi(>."] {
        stopped("macro-dot-refused", keys, "normal\n", twice);
    }
    // A change that cannot begin leaves no insert open.
    let keys = "4GdG2G2CX<Esc>.";
    stopped("macro-dot-bell", keys, "normal\n", ["ab cd", "", ""]);
    // `gv` brings back the one `.` made, on the first line.
    let after = ["", "        ef gh", ""];
    stopped("macro-dot-bell", "3GVfz>gg.gv", "visual line\n", after);
}

#[test]
fn a_macro_a_bell_stops_keeps_its_selection() {
    let keys = "OVj9ap><Esc>\"addgg@a";
    stopped("macro-kept", keys, "visual line\n", ["", "", ""]);
    // Too few words, and an object that is not there.
    let keys = "OV9e><Esc>\"addgg@a";
    stopped("macro-kept", keys, "visual line\n", ["", "", ""]);
    let keys = "Ovi(><Esc>\"addgg@a";
    let after = ["ab d", "", "ef gh"];
    stopped("macro-kept", keys, "visual\n", after);
}

/// What `keys` leave of a text with something to find.
fn changed(name: &str, keys: &str) -> String {
    let rig = Rig::new(name);
    rig.file("file", b"abc ab\ncd ab e\nabc\nx ab ab\nab\ncdefg\nqab\n");
    let host = rig.searching(None);
    let mut tui =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, keys);
    typed(&mut tui, "ggyG");
    cat(&host, "registers/\"")
}

#[test]
fn a_selecting_search_is_run_again() {
    let rest = "abc\nx ab ab\nab\ncdefg\nqab\n";
    for (keys, left) in [
        ("v/ab<CR>d.", "b e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        ("v/ab<CR>d..", "bc\nx ab ab\nab\ncdefg\nqab\n"),
        ("Gv?b<CR>d.", "abc ab\ncd ab e\nabc\nx ab ab\n"),
        ("v2/ab<CR>d.", "b ab\nab\ncdefg\nqab\n"),
        ("vl/ab<CR>hd.", "ab e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        ("/ab<CR>ggvndgg0.", "bc\nx ab ab\nab\ncdefg\nqab\n"),
        ("V/ab<CR>d.", "x ab ab\nab\ncdefg\nqab\n"),
        ("v/ab<CR>d2.", "b e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        ("qav/ab<CR>dq@a.", "bc\nx ab ab\nab\ncdefg\nqab\n"),
        ("<C-v>/ab<CR>d.", "\nb e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        // An empty line stays one: the last pattern.
        ("/ab<CR>ggv/<CR>d.", "abc bc\nx ab ab\nab\ncdefg\nqab\n"),
        // A `.` leaves nothing in front of the next change.
        ("v/ab<CR>d.x.", "e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        // Its own search, not the last one.
        ("v/ab<CR>dG0?q<CR>gg0.", "b e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
        // The line as it was entered.
        ("v/ax<BS>b<CR>d.", "b e\nabc\nx ab ab\nab\ncdefg\nqab\n"),
    ] {
        assert_eq!(changed("dot-search", keys), left, "{keys}");
    }
    let inserted = "Qb\nQb e\n".to_owned() + rest;
    assert_eq!(changed("dot-search", "v/ab<CR>cQ<Esc>j0."), inserted);
}

/// A recording and a run begin, end and go on inside a selection.
#[test]
fn a_selection_records_and_runs_a_macro() {
    let rest = "abc\nx ab ab\nab\ncdefg\nqab\n";
    for (keys, left) in [
        ("qblq0v@bdj0.", "c ab\n ab e\n"),
        ("vqblqdj0.", "c ab\n ab e\n"),
        ("vlqbqdj0.", "c ab\n ab e\n"),
        ("qbvlqdj0.", "c ab\n ab e\n"),
        ("qblq0v2@bd", " ab\ncd ab e\n"),
    ] {
        let left = format!("{left}{rest}");
        assert_eq!(changed("macro-selection", keys), left, "{keys}");
    }
}

#[test]
fn a_search_that_selects_nothing_is_left_out() {
    let rest = "cd ab e\nabc\nx ab ab\nab\ncdefg\nqab\n";
    for (keys, first) in [
        ("v/qq<CR>d.", "c ab"),
        ("vl/qq<CR>d.", "ab"),
        ("v/ab<Esc>d.", "c ab"),
        ("vl/ab<Esc>d.", "ab"),
        ("v3/ab<Esc>ld.", "ab"),
        // Nor one with no pattern to take.
        ("vl/<CR>d.", "ab"),
    ] {
        let left = format!("{first}\n{rest}");
        assert_eq!(changed("dot-no-search", keys), left, "{keys}");
    }
    // `n` is typed again, and stops the `.` where it finds nothing.
    for keys in ["vlnd.", "/qq<CR>vlnd.", "/qq<CR>vl3Nd."] {
        let left = format!("c ab\n{rest}");
        assert_eq!(changed("dot-no-search", keys), left, "{keys}");
    }
}

/// The operator's column is the one `j` goes to, not the line's.
#[test]
fn an_abandoned_search_does_not_hold_the_wanted_column() {
    let left = "ABc ab\nd ab e\nabc\nx ab ab\nab\ncdefg\nqab\n";
    assert_eq!(changed("search-want", "vl/ab<Esc>~jx"), left);
}

#[test]
fn stale_draft_stops_the_remaining_macro_edits() {
    let rig = Rig::new("macro-stale");
    rig.file("file", b"abcdef\n");
    let host = rig.utilities();
    let mut first =
        opened(&host, one(Editor::new()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut first, "qaxq");
    let mut second = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut second, "A!<Esc>");
    assert_eq!(lines(&mut second)[..1], ["bcdef!"]);
    assert_eq!(lines(&mut first)[..1], ["bcdef"]);
    let mut observer = rig.client();
    let source = observer.resolve("/module/fs/root/file").unwrap();
    let buffer =
        observer.resolve(&format!("/module/text/{}", source.0)).unwrap();
    assert_eq!(observer.read_all(buffer).unwrap(), b"bcdef!\n");
    // The typed edit is pending when the macro's first edit flushes it.
    let ctx = host.own();
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes = "x3@a"
        .chars()
        .flat_map(|c| Key::Char(c).code().to_le_bytes())
        .collect();
    ops::put(&ctx, keyboard, bytes).unwrap();
    first.tick().unwrap();
    assert_eq!(lines(&mut first)[..1], ["cdef"]);
    assert_eq!(
        said(&mut first),
        "W12: changed in another Client. :w! keeps mine, :e! takes theirs"
    );
}

#[test]
fn stale_replay_reaches_its_first_edit_then_drops_its_tail() {
    let rig = Rig::new("macro-stale-motion");
    rig.file("file", b"abcdef\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut first = opened(
        &host,
        one(editor.clone()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut first, "qalxq");
    let mut second = opened(
        &rig.utilities(),
        one(Editor::new()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut second, "A!<Esc>");
    assert_eq!(lines(&mut first)[..1], ["acdef"]);
    assert_eq!(lines(&mut second)[..1], ["acdef!"]);
    let mut observer = rig.client();
    let source = observer.resolve("/module/fs/root/file").unwrap();
    let buffer =
        observer.resolve(&format!("/module/text/{}", source.0)).unwrap();
    assert_eq!(observer.read_all(buffer).unwrap(), b"acdef!\n");
    let ctx = host.own();
    let keyboard =
        cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes = "x3@a"
        .chars()
        .flat_map(|c| Key::Char(c).code().to_le_bytes())
        .collect();
    ops::put(&ctx, keyboard, bytes).unwrap();
    first.tick().unwrap();
    assert_eq!(lines(&mut first)[..1], ["adef"]);
    assert_eq!(
        said(&mut first),
        "W12: changed in another Client. :w! keeps mine, :e! takes theirs"
    );
    assert_eq!(
        editor.position(),
        (0, 2),
        "the first fed l ran; later l keys were discarded"
    );
    assert_eq!(observer.read_all(buffer).unwrap(), b"acdef!\n");
}

#[test]
fn a_dot_inside_a_run_ends_where_its_keys_end() {
    let rig = Rig::new("macro-dot-queue");
    // Line 1 is the run: one `.`, which the queue runs as its own
    // keys and not as one Effect of the engine's.
    rig.file("file", b".\nabc\nabc\n");
    let vim = Editor::new();
    let mut tui = opened(
        &rig.utilities(),
        one(vim.clone()),
        Clip::none(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    typed(&mut tui, "\"ayyjA!<Esc>j0@a");
    assert_eq!(lines(&mut tui)[..3], [".", "abc!", "abc!"]);
    typed(&mut tui, "u");
    assert_eq!(lines(&mut tui)[..3], [".", "abc!", "abc"]);
    assert_eq!(
        vim.position(),
        (2, 0),
        "the undo cursor is where the repeat was typed"
    );
}

/// `n` goes from the last line around to the first: the search knows how
/// long the text is that the `:s` before it left.
#[test]
fn a_macro_run_whole_searches_the_text_it_changed() {
    let rig = Rig::new("macro-search-length");
    let text = format!("ab\n{}d\n", "\n".repeat(10));
    rig.file("file", text.as_bytes());
    let host = rig.searching(None);
    let vim = Editor::new();
    let table = one(vim.clone());
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("file"), None).unwrap();
    typed(&mut tui, "qa:2,12s/^/x/g<CR>GnRz<Esc>q3@a");
    while vim.waiting() {
        tui.tick().unwrap();
    }
    let lines = "xxxx\n".repeat(10);
    assert_eq!(vim.text(), format!("zb\n{lines}xxxxd\n"));
}
