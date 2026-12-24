//! `bind`, the leader, and the keymap and the options as cells, over
//! the tui and the rig.
//!
//! Every bound key is a case here and none is in the corpus: nvim
//! reads no rc under `--clean` and a mapping there would have to be
//! typed `:nnoremap`, which is not `bind`. What the corpus carries is
//! the unbound Alt alone, which nvim and we type alike.

mod common;
#[path = "bind/groups.rs"]
mod groups;
#[path = "bind/timeout.rs"]
mod timeout;
use common::completed as typed;

use std::rc::Rc;

use common::cat;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, Seen, Stub, lines, listed, opened, said, status};

/// An editor over `note`, whose text is `text`, with one stub for
/// every region Vim hands on — the cli among them — and the Host its
/// cells are read through.
fn over(name: &str, text: &[u8]) -> (Rig, Tui, Rc<Host>, Seen) {
    let rig = Rig::new(name);
    rig.file("note", text);
    rig.file("other", b"elsewhere\n");
    let host = rig.utilities();
    let vim = Editor::new();
    let seen = Seen::default();
    let held = seen.clone();
    let table: Table = Box::new(move |want| match want {
        Want::Cell => Some((String::from("vim"), vim.booted())),
        _ => Some((
            String::from("cli"),
            Stub::typing(
                &held,
                "$ ",
                Box::new(|ctx, region, _| region.backs(ctx)),
            ),
        )),
    });
    let tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    (rig, tui, host, seen)
}

/// The three lines every scene here starts from.
fn three(test: &str) -> (Rig, Tui, Rc<Host>, Seen) {
    over(test, b"one\ntwo\nthree\n")
}

#[test]
fn a_bound_key_runs_its_line() {
    let (rig, mut tui, host, _seen) = three("bind-runs");
    assert_eq!(typed(&host, &mut tui, ":bind gw write<CR>"), Step::Changed);
    assert_eq!(said(&mut tui), "");
    typed(&host, &mut tui, "x");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n", "nothing written yet");
    typed(&host, &mut tui, "gw");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n");

    // The line went through the `:` door and not over the `:` line:
    // the history holds what was typed and nothing of the binding.
    typed(&host, &mut tui, ":<Up>");
    assert_eq!(said(&mut tui), ":bind gw write");
    typed(&host, &mut tui, "<Esc>");

    // Nor is it `@:`'s, which is still the last line a person typed:
    // `@:` runs the `bind` again and writes nothing.
    typed(&host, &mut tui, "x@:");
    assert_eq!(said(&mut tui), "");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n", "`@:` is not write");
}

/// nvim's rule: a mapping wins over the key's built-in meaning in the
/// mode it is mapped for (`:nnoremap <C-r> :3<CR>` is not redo). The
/// corpus carries that against nvim as `bind-shadows-redo`,
/// `bind-shadows-u` and `bind-shadows-dd`; here the same rule over
/// the tui, where undo and redo are the host's own and not the
/// engine's effect alone, and in visual, which no corpus case reaches
/// (nvim reads no rc under `--clean`).
#[test]
fn a_bound_key_shadows_the_built_in() {
    let (rig, mut tui, host, _seen) = three("bind-shadows");
    typed(&host, &mut tui, ":bind <lt>C-r> 3<CR>");
    assert_eq!(said(&mut tui), "");
    typed(&host, &mut tui, "xu");
    assert_eq!(lines(&mut tui)[..1], ["one"], "the `x` undone");

    // Redo is the host's, over the revisions it keeps; the binding is
    // asked first, so the text stands where undo left it.
    typed(&host, &mut tui, "<C-r>");
    assert_eq!(lines(&mut tui)[..1], ["one"], "the binding, not redo");
    assert!(status(&mut tui).starts_with("note  3:1"), "{}", status(&mut tui));

    // `u` likewise: bound, it is its line and not undo.
    typed(&host, &mut tui, ":bind u write<CR>gg");
    typed(&host, &mut tui, "xu");
    assert_eq!(lines(&mut tui)[..1], ["ne"], "the binding, not undo");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n", "its line wrote");

    // Visual is the other mode the map answers in: a bound `d` is its
    // line there too, and leaves visual as a typed `:` does.
    typed(&host, &mut tui, ":bind d nohlsearch<CR>vld");
    assert_eq!(lines(&mut tui)[..1], ["ne"], "the binding, not delete");
    assert_eq!(cat(&host, "mode"), "normal\n");
}

#[test]
fn bind_fills_two_fields_and_w_is_unchanged() {
    let (rig, mut tui, host, _seen) = three("bind-two-fields");
    typed(&host, &mut tui, ":bind <lt>Leader>w write my file<CR>");
    assert_eq!(said(&mut tui), "");
    typed(&host, &mut tui, "x<Space>w");
    assert_eq!(rig.disk("my file"), b"ne\ntwo\nthree\n");

    // A name with one positional still takes the rest of the line
    // whole, spaces and all.
    typed(&host, &mut tui, ":w other file<CR>");
    assert_eq!(rig.disk("other file"), b"ne\ntwo\nthree\n");
}

#[test]
fn bind_with_no_line_unbinds() {
    let (rig, mut tui, host, _seen) = three("bind-unbind");
    typed(&host, &mut tui, ":bind gw write<CR>");
    typed(&host, &mut tui, "x");
    typed(&host, &mut tui, ":bind gw<CR>");
    assert_eq!(said(&mut tui), "");
    typed(&host, &mut tui, "gw");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n", "no binding ran");
    typed(&host, &mut tui, ":bind gw<CR>");
    assert_eq!(said(&mut tui), "E31: No such mapping");
}

#[test]
fn a_bad_notation_is_said_and_nothing_bound() {
    let (_rig, mut tui, host, _seen) = three("bind-bad-notation");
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
    typed(&host, &mut tui, ":bind <lt>Nope> cli<CR>");
    assert_eq!(said(&mut tui), "E474: Invalid argument: <Nope>");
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
        ),
        "as it was"
    );
}

#[test]
fn help_bind_says_its_form() {
    let (_rig, mut tui, host, _seen) = three("bind-help");
    typed(&host, &mut tui, ":help \"bind\"<CR>");
    let help = said(&mut tui);
    assert!(help.starts_with("bind [keys] [line]"), "{help}");
    assert!(help.contains("Bind keys to a command line"), "{help}");
    let names = listed(&host, "/self/vim/bin");
    for name in [
        "bind",
        "FipeRun",
        "FipeRunNext",
        "FipeRunAll",
        "FipeRestart",
        "FipeRepl",
    ] {
        assert!(names.iter().any(|listed| listed == name), "{name}");
    }

    // `b` is one of `buffer`'s own abbreviations, an exact name under
    // `bin` and not a prefix resolved at the call.
    typed(&host, &mut tui, ":e other<CR>:b 0<CR>");
    assert_eq!(said(&mut tui), "");
    assert_eq!(lines(&mut tui)[..3], ["one", "two", "three"]);
}

#[test]
fn leader_before_and_after_a_set() {
    let (rig, mut tui, host, _seen) = three("bind-leader");
    typed(&host, &mut tui, ":bind <lt>Leader>w write my file<CR>");
    typed(&host, &mut tui, ":set leader=\\<CR>");
    assert_eq!(said(&mut tui), "leader: \\");
    assert_eq!(cat(&host, "options/leader"), "\\\n");

    // The binding was made under Space and answers the leader as it is
    // now: the leader is read at the key.
    typed(&host, &mut tui, "x\\w");
    assert_eq!(rig.disk("my file"), b"ne\ntwo\nthree\n");

    typed(&host, &mut tui, ":set leader=<lt>Nope><CR>");
    assert_eq!(said(&mut tui), "E474: Invalid argument: leader=<Nope>");
    assert_eq!(cat(&host, "options/leader"), "\\\n", "still backslash");

    // A bare leader queries its value. Invalid forms keep it intact.
    for (arg, message) in [
        ("leader", "leader: \\"),
        ("noleader", "E474: Invalid argument: noleader"),
        ("leader=", "E474: Invalid argument: leader="),
        ("ic=1", "E474: Invalid argument: ic=1"),
        ("noic=1", "E474: Invalid argument: noic=1"),
        ("nosuch=1", "E518: Unknown option: nosuch=1"),
    ] {
        typed(&host, &mut tui, &format!(":set {arg}<CR>"));
        assert_eq!(said(&mut tui), message, "{arg}");
    }
    assert_eq!(cat(&host, "options/leader"), "\\\n", "still backslash");
}

#[test]
fn the_later_binding_wins_after_a_leader_change() {
    let (rig, mut tui, host, _seen) = three("bind-leader-order");
    typed(&host, &mut tui, ":bind <lt>Leader>w write<CR>");
    typed(&host, &mut tui, ":set leader=,<CR>");
    typed(&host, &mut tui, ":bind \\w quit<CR>");
    typed(&host, &mut tui, ":set leader=\\<CR>");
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
            "bind <Leader>w write\n",
            "bind <Leader>y \"point -yank\" \"Copy point to clipboard\"\n",
            "bind <M-x> \"cli\" \"Open CLI\"\n",
            "bind <S-CR> \"FipeRunNext\" \"Run next code bloc",
            "k\"\n",
            "bind [b \"bprevious\" \"Previous buffer\"\n",
            "bind [d \"DiagnosticPrevious\" \"Previous diagnostic\"\n",
            "bind [h \"GitPreviousHunk\" \"Previous Git hunk\"\n",
            "bind \\w quit\n",
            "bind ]b \"bnext\" \"Next buffer\"\n",
            "bind ]d \"DiagnosticNext\" \"Next diagnostic\"\n",
            "bind ]h \"GitNextHunk\" \"Next Git hunk\"\n",
            "bind -in window.kind=directory q \"quit\" \"Close the listing\"\n",
        )
    );

    // The later quit refuses to discard the edit.
    typed(&host, &mut tui, "x\\w");
    assert!(said(&mut tui).starts_with("E37:"));
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n");

    // One unbind takes both, and there is nothing left to take.
    typed(&host, &mut tui, ":bind \\w<CR>");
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
    typed(&host, &mut tui, ":bind \\w<CR>");
    assert_eq!(said(&mut tui), "E31: No such mapping");
}

#[test]
fn option_cells_preserve_legacy_values_and_expose_view_options() {
    let (_rig, mut tui, host, _seen) = three("bind-options");

    assert_eq!(
        listed(&host, "/self/vim"),
        [
            "env",
            "windows",
            "view",
            "over",
            "mode",
            "kind",
            "pending",
            "saving",
            "registers",
            "marks",
            "jumps",
            "recording",
            "options",
            "folds",
            "keymap",
            "point",
            "search",
            "searching",
            "prompt",
            "pick",
            "bin",
            "resolve",
            "messages",
            "0"
        ]
    );
    common::assert_looks(&host, "0");
    assert_eq!(
        listed(&host, "/self/vim/options"),
        [
            "ignorecase",
            "smartcase",
            "hlsearch",
            "vi",
            "pointhost",
            "pointrelative",
            "pointtext",
            "leader",
            "timeoutlen",
            "number",
            "relativenumber",
            "wrap",
            "linebreak",
            "breakindent",
            "showbreak",
            "cursorline",
            "indentguides",
            "rainbowbrackets",
            "conceal",
            "syntax",
            "colorcolumn",
            "scrolloff",
            "sidescrolloff",
            "list",
            "listchars",
            "signcolumn",
            "foldlevel",
            "foldcolumn",
            "tabstop",
            "shiftwidth",
            "foldmethod",
            "foldignore",
            "scrollbar",
            "kinetic",
            "autoresize",
            "autozoom",
            "focuscolumns",
            "upstream",
            "showtabline",
            "colorscheme",
            "output",
            "explorer",
        ]
    );

    assert_eq!(cat(&host, "options/breakindent"), "1\n");
    assert_eq!(cat(&host, "options/output"), "bottom\n");
    assert_eq!(cat(&host, "options/explorer"), "side\n");
    assert_eq!(cat(&host, "options/showbreak"), "↪\n");
    assert_eq!(cat(&host, "options/indentguides"), "1\n");
    typed(&host, &mut tui, ":set noindentguides<CR>");
    assert_eq!(cat(&host, "options/indentguides"), "0\n");
    assert_eq!(cat(&host, "options/ignorecase"), "0\n");
    typed(&host, &mut tui, ":set ic<CR>");
    assert_eq!(cat(&host, "options/ignorecase"), "1\n");
    assert_eq!(cat(&host, "options/smartcase"), "0\n");
    // `hlsearch` is off until it is asked for, which is the engine's
    // own default and what the cell is a reading of.
    assert_eq!(cat(&host, "options/hlsearch"), "0\n");
    typed(&host, &mut tui, ":set hls<CR>");
    assert_eq!(cat(&host, "options/hlsearch"), "1\n");
    assert_eq!(cat(&host, "options/vi"), "0\n");
    assert_eq!(cat(&host, "options/leader"), "<Space>\n");
    typed(&host, &mut tui, ":set leader=\\<CR>");
    assert_eq!(cat(&host, "options/leader"), "\\\n");

    // No cell is a writer: `set` is, and a redirect into one is
    // refused by the tree with the option left where it stood.
    typed(&host, &mut tui, ":cat note | put /self/vim/options/ignorecase<CR>");
    assert_ne!(said(&mut tui), "", "the redirect was refused");
    assert_eq!(cat(&host, "options/ignorecase"), "1\n");
}

#[test]
fn the_keymap_cell_is_a_script_that_makes_it() {
    let (_rig, mut tui, host, _seen) = three("bind-keymap-cell");
    typed(&host, &mut tui, ":bind <lt>Leader>w write<CR>");
    typed(&host, &mut tui, ":bind <lt>M-x><CR>");
    let script = cat(&host, "keymap");
    assert_eq!(
        script,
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
            "bind <Leader>w write\n",
            "bind <Leader>y \"point -yank\" \"Copy point to clipboard\"\n",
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
        "an unbound default is no line"
    );

    // The text run as lines makes the bindings it lists on a second
    // editor, and claims no more: that one has its own default.
    let second = Rig::new("bind-keymap-cell-again");
    second.file("note", b"one\ntwo\nthree\n");
    let host = second.utilities();
    let vim = Editor::with_init(script);
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    typed(&host, &mut tui, "x<Space>w");
    assert_eq!(second.disk("note"), b"ne\ntwo\nthree\n");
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
            "bind <Leader>w write\n",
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
}

#[test]
fn a_bound_alt_in_visual_runs_its_line_and_leaves_visual() {
    let (rig, mut tui, host, _seen) = three("bind-alt-visual");
    typed(&host, &mut tui, ":bind <lt>M-w> write<CR>");
    typed(&host, &mut tui, "x");
    typed(&host, &mut tui, "v<M-w>");
    // The line ran with the selection's own `'<,'>` on it, which is
    // what nvim's `vnoremap <M-w> :write<CR>` runs: `:'<,'>write`, a
    // partial buffer over the draft's own file, E140 without a bang.
    // The message is the proof the line ran; nothing was written.
    assert_eq!(said(&mut tui), "E140: Use ! to write partial buffer");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n");
    assert_eq!(cat(&host, "mode"), "normal\n", "visual was left first");
    // No `<Esc>` and no `w` were let go, so the cursor never moved.
    assert!(status(&mut tui).starts_with("note  1:1"), "{}", status(&mut tui));
}

#[test]
fn a_bound_line_in_visual_finds_no_selection() {
    let (_rig, mut tui, host, _seen) = over("bind-visual-edit", b"abcdef\n");
    typed(&host, &mut tui, ":bind gs %s/bcdef//<CR>");
    typed(&host, &mut tui, "$vgs");
    assert_eq!(lines(&mut tui)[..1], ["a"]);
    assert_eq!(cat(&host, "mode"), "normal\n");

    // The selection is gone with visual, so nothing slices past the
    // end of a line the line itself edited.
    typed(&host, &mut tui, "d");
    assert_eq!(lines(&mut tui)[..1], ["a"]);
    assert_eq!(cat(&host, "mode"), "normal\n");
}

#[test]
fn a_bound_line_from_visual_carries_the_range() {
    let (_rig, mut tui, host, _seen) = three("bind-visual-range");
    typed(&host, &mut tui, ":bind gd delete<CR>");

    // A line of its own address keeps it, as `:'<,'>%s` does in nvim.
    typed(&host, &mut tui, ":bind gp %point<CR>");
    typed(&host, &mut tui, "Vjgp");
    assert_eq!(said(&mut tui), "/note:1-3", "the line's own `%` won");

    // nvim runs a `:` line from visual over `'<,'>`, typed or mapped:
    // the binding leaves visual and the line it runs sees the marks.
    typed(&host, &mut tui, "ggVjgd");
    assert_eq!(lines(&mut tui)[..1], ["three"], "two lines went");
    assert_eq!(cat(&host, "mode"), "normal\n");
}

#[test]
fn alt_x_opens_the_cli_buffer() {
    let (_rig, mut tui, host, seen) = three("bind-alt-x");
    assert_eq!(typed(&host, &mut tui, "<M-x>"), Step::Changed);
    assert_eq!(said(&mut tui), "$ ", "the cli was asked for");
    assert_eq!(seen.borrow().len(), 1);

    // The map is read in normal and visual alone, so an insert's
    // `<M-x>` is the Esc that ends it and then the char.
    typed(&host, &mut tui, " ");
    typed(&host, &mut tui, "i<M-x>");
    assert_eq!(lines(&mut tui)[..1], ["ne"]);
    assert_eq!(seen.borrow().len(), 1, "no second ask");
}

#[test]
fn a_bound_alt_behind_a_count_or_a_register_runs_alone() {
    let (_rig, mut tui, host, seen) = three("bind-alt-count");

    // A count before it is dropped and no part of the line.
    assert_eq!(typed(&host, &mut tui, "3<M-x>"), Step::Changed);
    assert_eq!(said(&mut tui), "$ ");
    typed(&host, &mut tui, " ");
    assert_eq!(cat(&host, "pending"), "");
    assert_eq!(lines(&mut tui)[..3], ["one", "two", "three"], "text whole");

    // A register before it, the same.
    assert_eq!(typed(&host, &mut tui, "\"a<M-x>"), Step::Changed);
    assert_eq!(said(&mut tui), "$ ");
    typed(&host, &mut tui, " ");
    assert_eq!(cat(&host, "pending"), "");
    assert_eq!(seen.borrow().len(), 2);

    // An operator waiting is not a count: the Alt is `<Esc>` then the
    // char, which drops the operator and takes one char.
    typed(&host, &mut tui, "d<M-x>");
    assert_eq!(lines(&mut tui)[..1], ["ne"]);
    assert_eq!(seen.borrow().len(), 2, "no third ask");
}

#[test]
fn a_count_or_a_register_before_a_bound_key_is_not_the_bindings() {
    let (rig, mut tui, host, _seen) = three("bind-counted");
    typed(&host, &mut tui, ":bind \\w write<CR>");
    typed(&host, &mut tui, "x");

    // nvim hands its count to the right side and runs the mapping
    // under the register; here neither key is the binding's, so the
    // keys are themselves and the file is not written.
    typed(&host, &mut tui, "3\\w");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n", "`3\\w` is not `\\w`");
    typed(&host, &mut tui, "\"a\\w");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n", "`\"a\\w` is not `\\w`");

    // A bound Alt is the one exception, and what stood before it is
    // dropped: the `3` does not reach the `x` after it, and the `"a`
    // does not take the yank.
    typed(&host, &mut tui, ":bind <lt>M-n> nohlsearch<CR>");
    typed(&host, &mut tui, "gg3<M-n>x");
    assert_eq!(lines(&mut tui)[..1], ["e"], "one char, not three");
    assert_eq!(cat(&host, "pending"), "");
    typed(&host, &mut tui, "\"b<M-n>yy");
    assert_eq!(cat(&host, "registers/b"), "", "the register was dropped");
    assert_eq!(cat(&host, "registers/\""), "e\n");
}

#[test]
fn a_bound_alt_a_prefix_let_go_runs_alone() {
    let (_rig, mut tui, host, seen) = three("bind-alt-past");
    typed(&host, &mut tui, ":bind ,w write<CR>");
    assert_eq!(typed(&host, &mut tui, ",<M-x>"), Step::Changed);
    assert_eq!(said(&mut tui), "$ ");
    typed(&host, &mut tui, " ");
    assert_eq!(seen.borrow().len(), 1);
    assert_eq!(lines(&mut tui)[..3], ["one", "two", "three"], "text whole");
}

#[test]
fn a_released_alt_is_drained_to_its_end() {
    let (_rig, mut tui, host, _seen) =
        over("bind-alt-drain", b"abc\ndef\nghi\n");
    typed(&host, &mut tui, ":bind \\w write<CR>");
    typed(&host, &mut tui, "\\<M-j>x");
    assert_eq!(lines(&mut tui)[..3], ["abc", "ef", "ghi"]);
}

#[test]
fn a_macro_runs_a_binding() {
    let (rig, mut tui, host, _seen) = three("bind-macro");
    typed(&host, &mut tui, ":bind \\w write<CR>");
    typed(&host, &mut tui, "xqa\\wq");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n");
    typed(&host, &mut tui, "x@a");
    assert_eq!(rig.disk("note"), b"e\ntwo\nthree\n");
}

#[test]
fn a_macro_over_a_bound_prefix_is_one_run() {
    let (_rig, mut tui, host, _seen) =
        over("bind-macro-prefix", b"1\n2\n3\n4\n5\n6\n7\n8\n");
    typed(&host, &mut tui, ":bind dx write<CR>");
    typed(&host, &mut tui, "qaddjddq");
    assert_eq!(lines(&mut tui)[..6], ["2", "4", "5", "6", "7", "8"]);
    typed(&host, &mut tui, "@a");
    assert_eq!(lines(&mut tui)[..4], ["2", "5", "7", "8"]);

    // One `u` restores the whole run: every edit of it joined the one
    // revision, the keys a failed prefix let go among them.
    typed(&host, &mut tui, "u");
    assert_eq!(lines(&mut tui)[..6], ["2", "4", "5", "6", "7", "8"]);
}

#[test]
fn a_recursive_macro_over_a_bound_prefix_ends_at_the_budget() {
    let (_rig, mut tui, host, _seen) = over("bind-macro-budget", b"\n");
    typed(&host, &mut tui, ":bind dx write<CR>");
    typed(&host, &mut tui, "qaq");
    typed(&host, &mut tui, "qadl@aq");
    typed(&host, &mut tui, "@a");
    assert_eq!(said(&mut tui), "@: stopped after 100000 keys");
}

#[test]
fn exact_with_longer_in_a_macro_waits_for_a_typed_key() {
    let (rig, mut tui, host, _seen) = three("bind-macro-longer");
    typed(&host, &mut tui, ":bind \\w write<CR>");
    typed(&host, &mut tui, "qa\\wq");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n");
    typed(&host, &mut tui, ":bind \\wz quit<CR>");
    typed(&host, &mut tui, "x");

    // The fed keys end at a Longer, and nothing settles them: no
    // timeout reaches a Plugin.
    typed(&host, &mut tui, "@a");
    assert_eq!(rig.disk("note"), b"one\ntwo\nthree\n", "held, not run");

    // The next typed key settles it, and is let go after the line.
    typed(&host, &mut tui, "j");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n");
}

#[test]
fn a_bell_drops_released_macro_keys_but_keeps_typed_keys() {
    let (_rig, mut tui, host, _seen) = over("bind-bell", b"abc\nh\n");
    typed(&host, &mut tui, ":bind hz nohlsearch<CR>");

    // `hx` typed at column 0: `h` rings, and the typed `x` it let go
    // is kept and takes its char.
    typed(&host, &mut tui, "qahxq");
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
    typed(&host, &mut tui, "u");
    assert_eq!(lines(&mut tui)[..1], ["abc"]);

    // Fed, the same two keys are the macro's: the bell the `h` rang
    // drops the `x` with the rest of that run.
    typed(&host, &mut tui, "@a");
    assert_eq!(lines(&mut tui)[..1], ["abc"]);

    // A key typed after a cancelled run is not dropped with it.
    typed(&host, &mut tui, "@ax");
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
    typed(&host, &mut tui, "u");

    // A prefix a macro left half held, finished by a typed key: each
    // goes back in the origin it was taken with, so the fed `h` rings
    // and the typed `x` after it still stands.
    typed(&host, &mut tui, "j\"bylgg@bx");
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
}

#[test]
fn an_exact_prefix_with_longer_runs_on_mismatch() {
    let (rig, mut tui, host, _seen) = three("bind-longer-mismatch");
    typed(&host, &mut tui, ":bind ,w write<CR>");
    typed(&host, &mut tui, ":bind ,wab quit<CR>");
    typed(&host, &mut tui, "x");
    typed(&host, &mut tui, ",wax");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n", "`,w` ran");
    assert_eq!(cat(&host, "mode"), "insert\n");
    assert_eq!(lines(&mut tui)[..1], ["nxe"], "`a` then `x`, in order");
}

/// A prefix that turns out to be none hands its keys back to the
/// built-ins, which is nvim's rule too: with only `<C-r>x` mapped,
/// `<C-r>l` ends where it ends with nothing mapped at all.
#[test]
fn a_failed_prefix_releases_to_the_built_in() {
    let (_rig, mut tui, host, _seen) = three("bind-releases");
    typed(&host, &mut tui, ":bind <lt>C-r>x nohlsearch<CR>");
    assert_eq!(said(&mut tui), "");
    typed(&host, &mut tui, "xu");
    assert_eq!(lines(&mut tui)[..1], ["one"], "the `x` undone");

    // `<C-r>` is a prefix and no binding of its own: the `l` settles
    // that none was typed, and both keys go to the built-ins in the
    // order they were held.
    typed(&host, &mut tui, "<C-r>l");
    assert_eq!(lines(&mut tui)[..1], ["ne"], "the key let go redid");
    assert!(status(&mut tui).starts_with("note  1:2"), "{}", status(&mut tui));
}

#[test]
fn a_budget_ending_at_a_prefix_is_not_finished_by_a_typed_key() {
    let (_rig, mut tui, host, _seen) =
        over("bind-budget-prefix", b"alpha beta gamma\n");
    typed(&host, &mut tui, ":bind ,w nohlsearch<CR>");

    // Nine fed keys a turn, and 100000 is one past a whole number of
    // them, so the run is cut with the `,` held and the `w` it wants
    // never fed.
    typed(&host, &mut tui, "qa,w<Esc><Esc><Esc><Esc><Esc>@aq");
    typed(&host, &mut tui, "@a");
    assert_eq!(said(&mut tui), "@: stopped after 100000 keys");

    // The typed key after it is itself: a macro that ended inside a
    // prefix cannot be finished by a person's next key.
    typed(&host, &mut tui, "wx");
    assert_eq!(lines(&mut tui)[..1], ["alpha eta gamma"]);
}

#[test]
fn keys_with_a_blank_and_a_line_with_a_newline_are_refused() {
    let (_rig, _tui, host, _seen) = three("bind-blanks");
    let ctx = host.own();
    let ran = |keys: &str, line: &str| {
        common::command(
            &ctx,
            "bind",
            vec![
                ("keys", reovim_sdk::dynamic::Value::Utf8(keys.into())),
                ("line", reovim_sdk::dynamic::Value::Utf8(line.into())),
                ("doc", reovim_sdk::dynamic::Value::Utf8(String::new())),
                ("conditions", reovim_sdk::dynamic::Value::Utf8(String::new())),
            ],
        )
    };

    // The cell is a script read back at blanks and at line ends, so
    // neither may be hidden inside a binding.
    assert_eq!(ran("", "write"), "E471: Argument required");
    assert_eq!(ran("a b", "write"), "E474: Invalid argument: a b");
    assert_eq!(
        ran("<Space>a", "write\nquit"),
        "E474: Invalid argument: write^Jquit"
    );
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
        ),
        "as it was"
    );
    assert_eq!(ran("<Space>b", "write"), "");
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
            "bind <Space>b write\n",
            "bind [b \"bprevious\" \"Previous buffer\"\n",
            "bind [d \"DiagnosticPrevious\" \"Previous diagnostic\"\n",
            "bind [h \"GitPreviousHunk\" \"Previous Git hunk\"\n",
            "bind ]b \"bnext\" \"Next buffer\"\n",
            "bind ]d \"DiagnosticNext\" \"Next diagnostic\"\n",
            "bind ]h \"GitNextHunk\" \"Next Git hunk\"\n",
            "bind -in window.kind=directory q \"quit\" \"Close the listing\"\n",
        )
    );
}

#[test]
fn a_bind_line_of_init_works() {
    let rig = Rig::new("bind-init");
    rig.file("note", b"one\ntwo\nthree\n");
    let host = rig.utilities();
    let vim = Editor::with_init(String::from(
        "set leader=\\\nbind <Leader>w write\n",
    ));
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note"), None).unwrap();
    typed(&host, &mut tui, "x\\w");
    assert_eq!(rig.disk("note"), b"ne\ntwo\nthree\n");
}

/// A key with a binding is an alias for a line, and a line may hold a
/// flag: `bind`'s `line` is the rest of the line by its declaration,
/// so `--backward` inside it is the bound line's word and never
/// `bind`'s own.
#[test]
fn a_bound_line_may_hold_a_flag() {
    let (_rig, mut tui, host, _seen) = three("bind-flag");
    typed(&host, &mut tui, ":bind <lt>C-r> search --backward<CR>");
    assert_eq!(said(&mut tui), "");
    assert!(
        cat(&host, "keymap").contains("bind <C-r> search --backward\n"),
        "{}",
        cat(&host, "keymap")
    );
}

/// A bound name whose declaration has no `address` field, run from
/// visual: `binding` puts `'<,'>` on every bound line a selection
/// runs, so the name is handed a range its grammar has none of, and
/// the answer is nvim's own E481 and not a usage line no person can
/// read.
#[test]
fn a_bound_name_with_no_address_is_e481_from_visual() {
    let (_rig, mut tui, host, _seen) = three("bind-visual-no-address");
    typed(&host, &mut tui, ":bind <lt>C-s> search<CR>");
    assert_eq!(said(&mut tui), "");

    // From normal the line stands alone and opens the prompt.
    typed(&host, &mut tui, "<C-s>");
    assert_eq!(said(&mut tui), "/");
    typed(&host, &mut tui, "<Esc>");

    // From visual it carries `'<,'>`, which `search` declares nothing
    // for.
    typed(&host, &mut tui, "v<C-s>");
    assert_eq!(said(&mut tui), "E481: No range allowed");
}

#[test]
fn documented_binding_replays_a_pipe_and_an_escaped_quote() {
    let (_rig, mut tui, host, _) = three("bind-described");
    typed(
        &host,
        &mut tui,
        r#":bind gx "search a | \"quoted\"" "Search example"<CR>"#,
    );
    assert_eq!(said(&mut tui), "");
    let script = cat(&host, "keymap");
    assert!(
        script.contains(r#"bind gx "search a | \"quoted\"" "Search example""#)
    );
    let rig = Rig::new("bind-described-replay");
    rig.file("note", b"text\n");
    let host = rig.utilities();
    let editor = Editor::with_init(script.clone());
    let mut tui = opened(
        &host,
        Box::new(move |_| Some(("vim".into(), editor.booted()))),
        Clip::none(),
        "",
        Some("note"),
        None,
    )
    .unwrap();
    lines(&mut tui);
    assert_eq!(cat(&host, "keymap"), script);
}
