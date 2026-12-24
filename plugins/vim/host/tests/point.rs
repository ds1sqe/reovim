//! `point`: where the cursor or the selection is, as `PATH:LOCATOR`,
//! the cell that reads it and the `<Leader>y` that puts it on the
//! clipboard.
//!
//! The grammar is text's own and the locator is the view's: a line, a
//! line and a column, or a span as `LINE-LINE`, `LINE.COL-COL` or
//! `LINE.COL-LINE.COL`, every number 1-based and every column in bytes,
//! as nvim's `line()` and `col()` say them.

mod common;

use std::fmt::Write as _;
use std::rc::Rc;

use common::cat;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, listed, opened, said, typed};

/// Twenty lines of seven bytes each, so a column past the fourth is
/// on every one of them.
fn twenty() -> Vec<u8> {
    let written = |mut out: String, n: u32| {
        let _ = writeln!(out, "line-{n:02}");
        out
    };
    (1..=20).fold(String::new(), written).into_bytes()
}

/// An editor over `README.md`, with the clipboard `clip` makes of the
/// rig. Vim is the one Plugin here; no case opens a second region.
fn over(test: &str, clip: impl FnOnce(&Rig) -> Clip) -> (Rig, Tui, Rc<Host>) {
    let rig = Rig::new(test);
    rig.file("README.md", &twenty());
    let host = rig.utilities();
    let clip = clip(&rig);
    let vim = Editor::new();
    let table: Table = Box::new(move |want| match want {
        Want::Cell => Some((String::from("vim"), vim.booted())),
        _ => None,
    });
    let tui = opened(&host, table, clip, "", Some("README.md"), None).unwrap();
    (rig, tui, host)
}

/// The same, with no machine to yank to.
fn plain(test: &str) -> (Rig, Tui, Rc<Host>) {
    over(test, |_| Clip::none())
}

#[test]
fn the_cursor_is_path_line() {
    let (_rig, mut tui, host) = plain("point-cursor");
    typed(&mut tui, "11G:point<CR>");
    assert_eq!(said(&mut tui), "/README.md:11");

    // The cell is the same reading, for a script that never typed a
    // key: one method with arguments, one cell.
    assert_eq!(cat(&host, "point"), "/README.md:11\n");
    assert!(listed(&host, "/self/vim/bin").iter().any(|n| n == "point"));
}

#[test]
fn col_and_relative_are_flags() {
    let (rig, mut tui, _host) = plain("point-flags");
    std::fs::create_dir_all(rig.dir().join("sub")).unwrap();
    typed(&mut tui, "11G4l");

    typed(&mut tui, ":point -c<CR>");
    assert_eq!(said(&mut tui), "/README.md:11:5");
    typed(&mut tui, ":point -col<CR>");
    assert_eq!(said(&mut tui), "/README.md:11:5", "the whole name too");
    typed(&mut tui, ":point -r<CR>");
    assert_eq!(said(&mut tui), "README.md:11");
    typed(&mut tui, ":point -c -r<CR>");
    assert_eq!(said(&mut tui), "README.md:11:5", "both");

    // `--relative` is from where the editor stands, which `:cd`
    // moves: a file above it is reached by `..`.
    typed(&mut tui, ":cd sub<CR>");
    typed(&mut tui, ":point -r<CR>");
    assert_eq!(said(&mut tui), "../README.md:11");
    typed(&mut tui, ":point<CR>");
    assert_eq!(said(&mut tui), "/README.md:11", "the absolute one stands");
}

#[test]
fn help_point_says_its_flags() {
    let (_rig, mut tui, _host) = plain("point-help");
    typed(&mut tui, ":help \"point\"<CR>");
    assert_eq!(
        said(&mut tui),
        concat!(
            "point [-col] [-relative] [-yank] [-text] [-host]  ",
            "Print the current point or selected range as a locator."
        )
    );
}

#[test]
fn a_linewise_selection_is_from_to() {
    let (_rig, mut tui, host) = plain("point-linewise");
    typed(&mut tui, "12GV2j:point<CR>");
    assert_eq!(said(&mut tui), "/README.md:12-14");
    assert_eq!(cat(&host, "mode"), "normal\n");
}

#[test]
fn col_preserves_charwise_and_block_selection_corners() {
    let (_rig, mut tui, _host) = plain("point-corners");
    typed(&mut tui, "12G4lv3j2l:point -c<CR>");
    assert_eq!(said(&mut tui), "/README.md:12.5-15.7");

    // The corners in text order, whichever one the cursor was on.
    typed(&mut tui, "15G6l<C-v>3k2h:point -c<CR>");
    assert_eq!(said(&mut tui), "/README.md:12.5-15.7");
}

#[test]
fn a_typed_range_agrees() {
    let (_rig, mut tui, _host) = plain("point-typed-range");
    typed(&mut tui, "12G4lv3j2l<Esc>gv<Esc>");
    typed(&mut tui, ":'<lt>,'>point -c<CR>");
    assert_eq!(said(&mut tui), "/README.md:12.5-15.7");

    // The key and the line agree: what `'<,'>` names typed is what a
    // line run from the selection sees. A line with no address is
    // the cursor still.
    typed(&mut tui, "12G:point<CR>");
    assert_eq!(said(&mut tui), "/README.md:12", "no range, no selection");
}

#[test]
fn a_draft_has_no_file_name() {
    let rig = Rig::new("point-draft");
    let host = rig.utilities();
    let vim = Editor::new();
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let mut tui = opened(&host, table, Clip::none(), "", None, None).unwrap();
    typed(&mut tui, ":point<CR>");
    assert_eq!(said(&mut tui), "E32: No file name");
    assert_eq!(cat(&host, "point"), "E32: No file name\n");
}

#[test]
fn leader_y_puts_the_point_on_the_clipboard() {
    let (rig, mut tui, host) = over("point-leader-y", Rig::clipping);
    typed(&mut tui, "11G<Space>y");
    assert_eq!(rig.clipboard(), b"/README.md:11");
    assert_eq!(said(&mut tui), "/README.md:11");

    // The same key from visual: the binding leaves visual, the line
    // runs over `'<,'>`, and the mode is normal after it.
    typed(&mut tui, "12GV2j<Space>y");
    assert_eq!(rig.clipboard(), b"/README.md:12-14");
    assert_eq!(cat(&host, "mode"), "normal\n");

    // And the key from normal mode carries none of it: the range is
    // the selection the line came from, not the marks it left behind.
    typed(&mut tui, "11G<Space>y");
    assert_eq!(rig.clipboard(), b"/README.md:11");
}

#[test]
fn the_keymap_lists_the_default_and_bind_takes_it() {
    let (rig, mut tui, host) = over("point-keymap", Rig::clipping);
    assert_eq!(
        cat(&host, "keymap"),
        concat!(
            "bind <C-CR> \"FipeRun\" \"Run code block\"\n",
            "bind <Leader>Y \"point -yank -text\" ",
            "\"Copy reference and text\"\n",
            "bind <Leader>bd \"bd\" \"Close buffer\"\n",
            "bind <Leader>e \"ExplorerToggle\" \"Directory explorer\"\n",
            "bind <Leader>gb \"GitBranches\" \"Git branches\"\n",
            "bind <Leader>ghb \"GitBlameLine\" \"Blame line\"\n",
            "bind <Leader>ghp \"GitPreviewHunk\" \"Preview hunk\"\n",
            "bind <Leader>ghr \"GitResetHunk\" \"Reset hunk\"\n",
            "bind <Leader>ghs \"GitStageHunk\" \"Stage hunk\"\n",
            "bind <Leader>gl \"GitLog\" \"Git log\"\n",
            "bind <Leader>qa \"qa\" \"Quit all\"\n",
            include_str!("common/toggle-bindings.txt"),
            "bind <Leader>uo \"options\" \"Options list\"\n",
            "bind <Leader>w \"WindowMode\" \"Window mode\"\n",
            "bind <Leader>y \"point -yank\" \"Copy point to clipboard\"\n",
            "bind <M-x> \"cli\" \"Open CLI\"\n",
            "bind <S-CR> \"FipeRunNext\" \"Run next code bloc",
            "k\"\n",
            "bind [b \"bprevious\" \"Previous buffer\"\n",
            "bind [d \"DiagnosticPrevious\" \"Previous diagnostic\"\n",
            "bind [h \"GitPreviousHunk\" \"Previous Git hunk\"\n",
            "bind ]b \"bnext\" \"Next buffer\"\n",
            "bind ]d \"DiagnosticNext\" \"Next diagnostic\"\n",
            "bind ]h \"GitNextHunk\" \"Next Git hunk\"\n",
            "bind -in window.kind=directory q \"quit\" \"Close the listing\"\n",
        )
    );

    typed(&mut tui, ":bind <lt>Leader>y<CR>");
    assert_eq!(said(&mut tui), "");
    assert_eq!(
        cat(&host, "keymap"),
        concat!(
            "bind <C-CR> \"FipeRun\" \"Run code block\"\n",
            "bind <Leader>Y \"point -yank -text\" ",
            "\"Copy reference and text\"\n",
            "bind <Leader>bd \"bd\" \"Close buffer\"\n",
            "bind <Leader>e \"ExplorerToggle\" \"Directory explorer\"\n",
            "bind <Leader>gb \"GitBranches\" \"Git branches\"\n",
            "bind <Leader>ghb \"GitBlameLine\" \"Blame line\"\n",
            "bind <Leader>ghp \"GitPreviewHunk\" \"Preview hunk\"\n",
            "bind <Leader>ghr \"GitResetHunk\" \"Reset hunk\"\n",
            "bind <Leader>ghs \"GitStageHunk\" \"Stage hunk\"\n",
            "bind <Leader>gl \"GitLog\" \"Git log\"\n",
            "bind <Leader>qa \"qa\" \"Quit all\"\n",
            include_str!("common/toggle-bindings.txt"),
            "bind <Leader>uo \"options\" \"Options list\"\n",
            "bind <Leader>w \"WindowMode\" \"Window mode\"\n",
            "bind <M-x> \"cli\" \"Open CLI\"\n",
            "bind <S-CR> \"FipeRunNext\" \"Run next code bloc",
            "k\"\n",
            "bind [b \"bprevious\" \"Previous buffer\"\n",
            "bind [d \"DiagnosticPrevious\" \"Previous diagnostic\"\n",
            "bind [h \"GitPreviousHunk\" \"Previous Git hunk\"\n",
            "bind ]b \"bnext\" \"Next buffer\"\n",
            "bind ]d \"DiagnosticNext\" \"Next diagnostic\"\n",
            "bind ]h \"GitNextHunk\" \"Next Git hunk\"\n",
            "bind -in window.kind=directory q \"quit\" \"Close the listing\"\n",
        ),
    );

    // Space is itself again and `y` is the operator it always was.
    typed(&mut tui, "11G<Space>yy");
    assert_eq!(rig.clipboard(), b"", "nothing reached the machine");
    assert_eq!(cat(&host, "registers/\""), "line-11\n");
}

#[test]
fn the_default_copy_binding_preserves_point_errors_without_writing() {
    let rig = Rig::new("point-copy-error");
    let host = rig.utilities();
    let vim = Editor::new();
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let mut tui = opened(&host, table, rig.clipping(), "", None, None).unwrap();
    typed(&mut tui, "ikeep<Esc>yy");
    rig.clip(b"previous clipboard");
    for keys in ["<Space>y", "V<Space>y", "V<Space>Y", "<Space>Y"] {
        typed(&mut tui, keys);
        assert_eq!(said(&mut tui), "E32: No file name");
        assert_eq!(rig.clipboard(), b"previous clipboard");
        assert_eq!(cat(&host, "registers/\""), "keep\n");
    }
}

#[test]
fn each_selection_shape_copies_its_span_and_lands_where_yank_lands() {
    let (rig, mut tui, host) = over("point-shapes", Rig::clipping);
    for (keys, reference, cursor) in [
        ("12G04lv2l", "/README.md:12.5-7", "/README.md:12:5"),
        ("12G04lV3j", "/README.md:12-15", "/README.md:12:1"),
        ("15G02lv3k2l", "/README.md:12.5-15.3", "/README.md:12:5"),
        ("12G04l<C-v>3j2h", "/README.md:12-15", "/README.md:12:3"),
    ] {
        typed(&mut tui, keys);
        assert_eq!(cat(&host, "point").trim(), reference, "{keys}");
        typed(&mut tui, "<Space>y");
        assert_eq!(rig.clipboard(), reference.as_bytes(), "{keys}");
        assert_eq!(cat(&host, "registers/\""), reference);
        assert_eq!(said(&mut tui), reference);
        assert_eq!(cat(&host, "mode"), "normal\n");
        typed(&mut tui, ":point -c<CR>");
        assert_eq!(said(&mut tui), cursor, "{keys}");
    }
}

#[test]
fn pasted_home_references_reopen_the_copied_range_and_cursor_line() {
    let rig = Rig::new("point-round-trip");
    std::fs::create_dir(rig.dir().join("home")).unwrap();
    rig.file("home/notes.md", &twenty());
    rig.file("dest", b"");
    let host = rig.utilities();
    let editor = Editor::new();
    editor.set_home_directory(Some("/home".into()));
    let mut tui = opened(
        &host,
        common::one(editor),
        rig.clipping(),
        "",
        Some("home/notes.md"),
        None,
    )
    .unwrap();
    typed(&mut tui, "3GV2j<Space>y");
    assert_eq!(rig.clipboard(), b"~/notes.md:3-5");
    typed(&mut tui, ":e dest<CR>p0gF");
    assert_eq!(cat(&host, "mode"), "visual line\n");
    assert_eq!(cat(&host, "point").trim(), "~/notes.md:3-5");
    typed(&mut tui, "<Esc>7G<Space>y");
    assert_eq!(rig.clipboard(), b"~/notes.md:7");
    typed(&mut tui, ":e dest<CR>o<Esc>p0gd");
    assert_eq!(cat(&host, "mode"), "normal\n");
    assert_eq!(cat(&host, "point").trim(), "~/notes.md:7");

    typed(&mut tui, ":e /home-other.md<CR>iunsaved<Esc>V<Space>Y");
    assert_eq!(rig.clipboard(), b"/home-other.md:1\n```markdown\nunsaved\n```");
    assert_eq!(cat(&host, "point").trim(), "/home-other.md:1");
}

#[test]
fn fenced_copies_take_whole_draft_lines_and_the_file_language() {
    let (rig, mut tui, host) = over("point-fence", Rig::clipping);
    typed(&mut tui, "3GA!<Esc>");
    let expected =
        "/README.md:3-5\n```markdown\nline-03!\nline-04\nline-05\n```";
    for keys in ["3G2lv2jl", "3G2l<C-v>2jl", "5GV2k"] {
        typed(&mut tui, keys);
        typed(&mut tui, "<Space>Y");
        assert_eq!(rig.clipboard(), expected.as_bytes());
        assert_eq!(cat(&host, "registers/\""), format!("{expected}\n"));
        assert_eq!(cat(&host, "mode"), "normal\n");
        assert_eq!(said(&mut tui), "/README.md:3-5 (3 lines)");
    }
    rig.file("plain", b"```");
    typed(&mut tui, ":e plain<CR>V<Space>Y");
    assert_eq!(rig.clipboard(), b"/plain:1\n````\n```\n````");
    assert_eq!(said(&mut tui), "/plain:1 (1 line)");
    typed(&mut tui, "<Space>Y");
    assert_eq!(said(&mut tui), "Select lines to copy");
    assert_eq!(rig.clipboard(), b"/plain:1\n````\n```\n````");
    assert_eq!(cat(&host, "registers/\""), "/plain:1\n````\n```\n````\n");
}

#[test]
fn clipboard_failure_preserves_the_local_reference() {
    let (_rig, mut tui, host) = plain("point-no-clipboard");
    typed(&mut tui, "12G<Space>y");
    assert_eq!(said(&mut tui), "clipboard: no tool on PATH");
    assert_eq!(cat(&host, "registers/\""), "/README.md:12");
}

#[test]
fn fenced_puts_go_above_or_below_the_whole_destination_line() {
    let (rig, mut tui, _host) = over("point-linewise-put", Rig::clipping);
    rig.file("dest", b"before\nkeep this line\nafter\n");
    typed(&mut tui, "2GVj<Space>Y:e dest<CR>2G4lp");
    let block = ["/README.md:2-3", "```markdown", "line-02", "line-03", "```"];
    let rows = reovim_rig::lines(&mut tui);
    assert_eq!(&rows[..2], &["before", "keep this line"]);
    assert_eq!(&rows[2..7], &block);
    assert_eq!(rows[7], "after");
    typed(&mut tui, "u2G4lP");
    let rows = reovim_rig::lines(&mut tui);
    assert_eq!(rows[0], "before");
    assert_eq!(&rows[1..6], &block);
    assert_eq!(&rows[6..8], &["keep this line", "after"]);

    typed(&mut tui, "u2G<Space>y04lp");
    let rows = reovim_rig::lines(&mut tui);
    assert_eq!(&rows[..3], &["before", "keep /dest:2this line", "after"]);
}

/// What the copy writes, read back, selects the same text.
#[test]
fn a_copied_span_selects_the_same_text_again() {
    let rig = Rig::new("point-same-text");
    rig.file("a", "\té漢 word\n\nlast漢\n".repeat(3).as_bytes());
    rig.file("read", b"\n");
    let host = rig.utilities();
    let mut tui = opened(
        &host,
        common::one(Editor::new()),
        rig.clipping(),
        "",
        Some("a"),
        None,
    )
    .unwrap();
    for keys in [
        "4G0lv", "4G0lv3l", "4G0v$", "4G0lvjj", "6G$vkk", "5Gv", "5Gvj$",
        "7G0vG$", "4GVj", "6GVkk",
    ] {
        typed(&mut tui, &format!("{keys}y"));
        let text = cat(&host, "registers/\"");
        typed(&mut tui, &format!("{keys}<Space>y"));
        let reference = cat(&host, "registers/\"");
        typed(&mut tui, &format!("1G:e {reference}<CR>y"));
        assert_eq!(cat(&host, "registers/\""), text, "{keys} {reference}");
    }
}

/// Only an address that is the selection's own speaks for it.
#[test]
fn typed_lines_are_lines_beside_a_selection_of_characters() {
    let (_rig, mut tui, _host) = plain("point-typed-lines");
    typed(&mut tui, "12G2lvjj<Esc>:12,14point<CR>");
    assert_eq!(said(&mut tui), "/README.md:12-14");
}

/// An editor of the host `x1c` over `README.md`, `/home` its home.
fn on_x1c(test: &str) -> (Rig, Tui, Rc<Host>) {
    let rig = Rig::new(test);
    std::fs::create_dir(rig.dir().join("home")).unwrap();
    rig.file("README.md", &twenty());
    rig.file("home/notes.md", &twenty());
    let host = rig.utilities();
    let editor = Editor::new();
    editor.set_home_directory(Some("/home".into()));
    editor.set_host_name(Some("x1c".into()));
    let table = common::one(editor);
    let tui = opened(&host, table, rig.clipping(), "", Some("README.md"), None)
        .unwrap();
    (rig, tui, host)
}

#[test]
fn keys_set_what_a_copied_reference_has_and_the_row_shows_it() {
    let (rig, mut tui, host) = on_x1c("point-parts");
    typed(&mut tui, ":cd home<CR>:e notes.md<CR>3G");
    typed(&mut tui, "<Space>trr");
    assert_eq!(said(&mut tui), "pointrelative: on, notes.md:3");
    typed(&mut tui, "<Space>y");
    assert_eq!(rig.clipboard(), b"notes.md:3");
    // The other host does not know where this editor stands.
    typed(&mut tui, "<Space>trh");
    assert_eq!(said(&mut tui), "pointhost: on, x1c:~/notes.md:3");
    typed(&mut tui, ":e /README.md<CR>12GV2j<Space>y");
    assert_eq!(rig.clipboard(), b"x1c:/README.md:12-14");
    typed(&mut tui, "<Space>trt");
    assert_eq!(said(&mut tui), "pointtext: on, x1c:/README.md:12");
    typed(&mut tui, "V<Space>y");
    let fenced = b"x1c:/README.md:12\n```markdown\nline-12\n```";
    assert_eq!(rig.clipboard(), fenced);
    // The cursor alone selects no text to copy.
    typed(&mut tui, "<Space>y");
    assert_eq!(rig.clipboard(), b"x1c:/README.md:12");
    // What a script reads does not follow the person's choice.
    assert_eq!(cat(&host, "point"), "/README.md:12\n");
    typed(&mut tui, "<Space>trh");
    assert_eq!(said(&mut tui), "pointhost: off, ../README.md:12");
}

#[test]
fn a_flag_puts_the_host_in_front_for_one_call() {
    let (_rig, mut tui, _host) = on_x1c("point-host-flag");
    for flags in ["-host", "-h", "-host -relative", "-hr"] {
        typed(&mut tui, &format!(":point {flags}<CR>"));
        assert_eq!(said(&mut tui), "x1c:/README.md:1", "{flags}");
    }
    typed(&mut tui, ":point<CR>");
    assert_eq!(said(&mut tui), "/README.md:1");
}

#[test]
fn a_reference_with_a_host_opens_on_that_host_alone() {
    let (rig, mut tui, host) = on_x1c("point-host-open");
    rig.file("read", b"(x1c:~/notes.md:3.2-4).\n");
    for keys in
        [":e x1c:~/notes.md:3.2-4<CR>", ":e read<CR>gF", ":e read<CR>gd"]
    {
        typed(&mut tui, keys);
        assert_eq!(cat(&host, "mode"), "visual\n", "{keys}");
        assert_eq!(cat(&host, "point").trim(), "~/notes.md:3.2-4", "{keys}");
        typed(&mut tui, "<Esc>:e README.md<CR>");
    }
    rig.file("read", b"srv:~/notes.md:3\n");
    typed(&mut tui, ":e read<CR>");
    for keys in [
        ":e srv:~/notes.md:3<CR>",
        ":split srv:~/notes.md:3<CR>",
        ":tabnew srv:~/notes.md:3<CR>",
        "gF",
        "gd",
    ] {
        typed(&mut tui, keys);
        let row = said(&mut tui);
        assert_eq!(row, "\"~/notes.md:3\" is on the host srv", "{keys}");
        assert_eq!(cat(&host, "point").trim(), "/read:1", "{keys}");
    }
}

#[test]
fn a_file_with_a_colon_in_its_name_is_no_host() {
    let (rig, mut tui, host) = on_x1c("point-host-file");
    std::fs::create_dir(rig.dir().join("srv:")).unwrap();
    rig.file("srv:/a", b"here\n");
    typed(&mut tui, ":e srv:/a:1<CR>");
    assert_eq!(cat(&host, "point").trim(), "/srv:/a:1");
}

/// The names under the rig's directory, with what `:w` makes on its way.
fn tree(rig: &Rig) -> Vec<String> {
    let mut left = vec![rig.dir().to_path_buf()];
    let mut found = Vec::new();
    while let Some(dir) = left.pop() {
        for entry in dir.read_dir().unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(rig.dir()).unwrap();
            found.push(name.to_str().unwrap().into());
            left.extend(path.is_dir().then_some(path));
        }
    }
    found.sort();
    found
}

#[test]
fn a_name_on_another_host_is_not_written() {
    let (rig, mut tui, host) = on_x1c("point-host-write");
    let before = tree(&rig);
    let said_here = "\"~/new\" is on the host srv. A file here: ./srv:~/new";
    typed(&mut tui, "ix<Esc>");
    let lines = ["w", "w!", "up", "wq", "x", "2,3w", "2,3w!"];
    for (at, line) in lines.into_iter().enumerate() {
        let keys = format!("<Esc>:{line} srv:~/new<CR>");
        common::completed(&host, &mut tui, &keys);
        let messages = cat(&host, "messages");
        let count = messages.matches(said_here).count();
        assert_eq!(count, at + 1, "{line}: {messages}");
        assert_eq!(tree(&rig), before, "{line}");
    }
    assert_eq!(rig.disk("README.md"), twenty());
}

#[test]
fn a_name_on_this_host_is_written_as_without_the_host() {
    let (rig, mut tui, host) = on_x1c("point-host-write-own");
    let all = String::from_utf8(twenty()).unwrap();
    for (line, file, text) in [
        ("w x1c:~/a", "home/a", all.as_str()),
        ("w X1C:/home/b", "home/b", &all),
        ("2,3w x1c:~/c", "home/c", "line-02\nline-03\n"),
        ("w! x1c:~/notes.md", "home/notes.md", &all),
        ("w ~/d", "home/d", &all),
        ("w ./srv:~/e", "srv:~/e", &all),
        ("w! srv:~/e", "srv:~/e", &all),
    ] {
        common::completed(&host, &mut tui, &format!(":{line}<CR>"));
        assert_eq!(rig.disk(file), text.as_bytes(), "{line}");
    }
    assert!(!rig.dir().join("~").exists());
}
