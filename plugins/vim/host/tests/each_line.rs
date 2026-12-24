//! `V` and `@` with a register: its keys on each line of the selection,
//! as Neovim's default map runs them.
mod common;

use std::rc::Rc;
use std::thread;

use common::{cat, one};
use reovim_client::dev::Clip;
use reovim_client::{Host, SELF};
use reovim_client_tui::Tui;
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, said, typed};
use reovim_sdk::{cell, ops};

/// What Neovim 0.13.0 leaves after keys typed one by one, one row a line:
/// register a, register b, the keys, then the text with `/` between its
/// lines, the cursor and the mode.
const ROWS: &str = include_str!("each_line/rows.txt");

const TEXT: &str = "one two\nthree four\nfive six\nseven eight\nnine ten\n";

/// An editor on `text`, its registers a and b set as if yanked.
fn started(
    rig: &Rig,
    vim: &Rc<Editor>,
    [a, b]: [&str; 2],
    text: &str,
) -> (Rc<Host>, Tui) {
    let raw = |keys: &str| {
        [("<Esc>", "\u{1b}"), ("<CR>", "\r"), ("<C-c>", "\u{3}")]
            .into_iter()
            .chain([("<C-v>", "\u{16}"), ("<C-w>", "\u{17}")])
            .fold(keys.to_string(), |keys, (name, c)| keys.replace(name, c))
    };
    let text = format!("{}\n{}\n{text}", raw(a), raw(b));
    rig.file("file", text.as_bytes());
    let host = rig.searching(None);
    let mut tui =
        opened(&host, one(vim.clone()), Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut tui, "\"ay$j\"by$kdddd");
    (host, tui)
}

/// The text, `/` between its lines.
fn text(vim: &Editor) -> String {
    vim.text().trim_end_matches('\n').replace('\n', "/")
}

/// What `row`'s keys leave here, and what it says they do; `sliced`, each
/// look at the clock ends the frame.
fn left(name: &str, row: &str, sliced: bool) -> (String, String) {
    let cells: Vec<&str> = row.split(" | ").collect();
    let [a, b, keys, ..] = cells[..] else { panic!("{row}") };
    let rig = Rig::new(name);
    let vim = Editor::new();
    if sliced {
        vim.slice_after(0);
    }
    let (host, mut tui) = started(&rig, &vim, [a, b], TEXT);
    pressed(&vim, &mut tui, keys);
    let (line, column) = vim.position();
    let mode = cat(&host, "mode");
    let end = [&*text(&vim), &format!("{line},{column}"), mode.trim_end()];
    (end.join(" | "), cells[3..].join(" | "))
}

/// Each key after the work of the one before it.
fn pressed(vim: &Editor, tui: &mut Tui, text: &str) {
    for key in keys(text).unwrap() {
        tui.key(key).unwrap();
        ended(vim, tui);
    }
}

fn ended(vim: &Editor, tui: &mut Tui) {
    while vim.waiting() {
        tui.tick().unwrap();
    }
}

/// Keys that arrive with no frame between them.
fn together(host: &Rc<Host>, text: &str) {
    let ctx = host.own();
    let keyboard = cell::resolve(&ctx, SELF, "dev/input/keyboard").unwrap();
    let codes = keys(text).unwrap().into_iter();
    let codes = codes.flat_map(|key| key.code().to_le_bytes()).collect();
    ops::put(&ctx, keyboard, codes).unwrap();
}

fn as_in_neovim(sliced: bool) {
    let rows: Vec<_> = ROWS.lines().enumerate().collect();
    let wrong = |&(n, row): &(usize, &str)| {
        let name = format!("each-line-row-{sliced}-{n}");
        let (ours, neovim) = left(&name, row, sliced);
        (ours != neovim).then(|| format!("{row:?}\n    here: {ours:?}\n"))
    };
    let checked = |part: &[(usize, &str)]| -> String {
        part.iter().filter_map(wrong).collect()
    };
    let wrong: String = thread::scope(|scope| {
        let mut runs = Vec::new();
        for part in rows.chunks(rows.len().div_ceil(8)) {
            runs.push(scope.spawn(move || checked(part)));
        }
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[test]
fn every_row_ends_as_in_neovim() {
    as_in_neovim(false);
}

#[test]
fn every_row_ends_as_in_neovim_over_many_frames() {
    as_in_neovim(true);
}

/// As every macro, up to the 256 edits that one step can hold.
#[test]
fn one_undo_takes_back_every_line() {
    let before = "ab\n".repeat(102);
    let rig = Rig::new("each-line-undo");
    let vim = Editor::new();
    let (_host, mut tui) = started(&rig, &vim, ["xA!<Esc>", "x"], &before);
    typed(&mut tui, "3GVG@a");
    assert_eq!(vim.text(), "ab\nab\n".to_string() + &"b!\n".repeat(100));
    typed(&mut tui, "u");
    ended(&vim, &mut tui);
    assert!(vim.text() == before, "one `u` takes all of it back");
    assert_eq!(vim.position(), (2, 0));
}

/// As with any macro: what is done stays, and no line comes after it.
#[test]
fn ctrl_c_ends_every_line() {
    let rig = Rig::new("each-line-stop");
    let vim = Editor::new();
    vim.slice_after(0);
    let lines = "ab\n".repeat(100);
    let (host, mut tui) = started(&rig, &vim, ["xiQ", "x"], &lines);
    typed(&mut tui, "VG@a");
    while !vim.text().contains("\nQb\nQb\n") {
        assert!(vim.waiting(), "it ended first");
        tui.tick().unwrap();
    }
    together(&host, "<C-c>");
    ended(&vim, &mut tui);
    let done = vim.text();
    assert!(done.ends_with("\nab\nab\n"), "{done}");
    assert_eq!(cat(&host, "mode"), "normal\n");
    typed(&mut tui, "Gx");
    ended(&vim, &mut tui);
    assert_eq!(vim.text(), done[..done.len() - 3].to_string() + "b\n");
}

/// The keys typed behind it wait for the last line, whose bell takes none.
#[test]
fn a_bell_keeps_what_was_typed_behind_the_lines() {
    let rig = Rig::new("each-line-typed");
    let vim = Editor::new();
    let (host, mut tui) = started(&rig, &vim, ["ftx", "x"], TEXT);
    together(&host, "VG@aggA?<Esc>");
    tui.tick().unwrap();
    ended(&vim, &mut tui);
    let after = "one wo?/three four/five six/seven eigh/nine en";
    assert_eq!(text(&vim), after);
}

/// A run that begins itself again has an end, and the next key works.
#[test]
fn a_run_of_itself_stops() {
    let rig = Rig::new("each-line-endless");
    let vim = Editor::new();
    let (_host, mut tui) = started(&rig, &vim, ["V@a", "x"], TEXT);
    typed(&mut tui, "Vj@a");
    assert_eq!(said(&mut tui), "@: stopped after 100000 keys");
    typed(&mut tui, "<Esc>ggx");
    let after = "ne two/three four/five six/seven eight/nine ten";
    assert_eq!(text(&vim), after);
}

/// The bound is for keys without end: each line has the whole of it.
#[test]
fn many_lines_are_not_too_many_keys() {
    let rig = Rig::new("each-line-budget");
    let vim = Editor::new();
    let long = "0".repeat(40_000) + "x";
    let (_host, mut tui) = started(&rig, &vim, [&long, "x"], TEXT);
    typed(&mut tui, "Vjj@a");
    let after = "ne two/hree four/ive six/seven eight/nine ten";
    assert_eq!(text(&vim), after);
}

/// `x` may be the start of a longer binding, and no key comes to tell.
#[test]
fn a_key_that_might_begin_a_binding_runs_on_its_line() {
    let rig = Rig::new("each-line-bound");
    let vim = Editor::new();
    let (_host, mut tui) = started(&rig, &vim, ["x", "x"], TEXT);
    typed(&mut tui, ":bind xy write<CR>Vj@a");
    let after = "ne two/hree four/five six/seven eight/nine ten";
    assert_eq!(text(&vim), after);
}

/// The first line's change is refused, and the other lines do not run.
#[test]
fn a_peers_edit_ends_every_line() {
    let rig = Rig::new("each-line-stale");
    let [vim, peer] = [Editor::new(), Editor::new()];
    let (host, mut tui) = started(&rig, &vim, ["\"qylx", "x"], TEXT);
    let utilities = rig.utilities();
    let table = one(peer);
    let mut other =
        opened(&utilities, table, Clip::none(), "", Some("file"), None)
            .unwrap();
    typed(&mut other, "GA!<Esc>");
    // The first change is on its way when the lines begin.
    together(&host, "xVj@a");
    tui.tick().unwrap();
    ended(&vim, &mut tui);
    assert!(said(&mut tui).starts_with("W12"), "{}", said(&mut tui));
    let mine = "ne two/three four/five six/seven eight/nine ten";
    assert_eq!(text(&vim), mine, "the typed one stands alone");
    assert_eq!((vim.position(), &*cat(&host, "registers/q")), ((0, 0), "n"));
}

#[test]
fn a_register_never_used_is_said() {
    let rig = Rig::new("each-line-none");
    let vim = Editor::new();
    let (_host, mut tui) = started(&rig, &vim, ["x", "x"], TEXT);
    typed(&mut tui, "Vj@@");
    assert_eq!(said(&mut tui), "E748: No previously used register");
}

/// Register a, register b, the keys and the message Neovim shows at the
/// end: a line that failed is still told of when a later one works.
#[test]
fn the_last_error_of_the_lines_is_said_at_their_end() {
    let v = "E486: Pattern not found: v";
    for (name, a, b, keys, message) in [
        ("middle", ":s/v/V/<CR>", "x", "Vjjj@a", v),
        ("then-x", ":s/v/V/<CR>x", "x", "Vjjj@a", v),
        ("none", ":s/v/V/<CR>", "x", "jjVj@a", ""),
        ("inner", ":s/v/V/<CR>", "Vj@ax", "jV@b", v),
        (
            "two",
            ":s/r/R/<CR>:s/v/V/<CR>",
            "x",
            "Vjj@a",
            "E486: Pattern not found: r",
        ),
        ("next", ":s/v/V/<CR>", ":s/s/S/<CR>", "Vjj@aVj@b", ""),
    ] {
        let rig = Rig::new(&format!("each-line-said-{name}"));
        let vim = Editor::new();
        let (_host, mut tui) = started(&rig, &vim, [a, b], TEXT);
        pressed(&vim, &mut tui, keys);
        assert_eq!(said(&mut tui), message, "{name}");
        pressed(&vim, &mut tui, "l");
        assert_eq!(said(&mut tui), "", "{name}: until the next key");
    }
}

/// A line too large to change is left as it is, and only that one.
#[test]
fn a_line_too_large_to_change_ends_alone_and_is_said() {
    let rig = Rig::new("each-line-large");
    let vim = Editor::new();
    let large = "o".repeat((15 << 20) + 1);
    let text = format!("oa\n{large}\nob\n");
    let (_host, mut tui) = started(&rig, &vim, ["gUU", "x"], &text);
    pressed(&vim, &mut tui, "Vjj@a");
    let after = format!("OA\n{large}\nOB\n");
    assert!(vim.text() == after, "the other two alone");
    assert_eq!(said(&mut tui), "E: the change is over 15 MiB");
}

/// A paste typed behind `@` waits, as behind any half command, and goes
/// in after the last line. Neovim drops it there.
#[test]
fn a_paste_before_the_register_goes_in_after_the_lines() {
    for (name, a, after) in [
        ("x", "x", "ne two/hXYree four/five six/seven eight/nine ten"),
        (
            "end",
            "A!<Esc>",
            "one two!/three four!XY/five six/seven eight/nine ten",
        ),
    ] {
        let rig = Rig::new(&format!("each-line-paste-{name}"));
        let vim = Editor::new();
        let (host, mut tui) = started(&rig, &vim, [a, "x"], TEXT);
        pressed(&vim, &mut tui, "Vj@");
        tui.key(vim.keep_paste("XY")).unwrap();
        pressed(&vim, &mut tui, "a");
        assert_eq!(text(&vim), after, "{name}");
        assert_eq!(cat(&host, "mode"), "normal\n", "{name}");
    }
}
