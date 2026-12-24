//! What a terminal pasted, in each mode.

mod common;

use std::rc::Rc;
use std::time::{Duration, Instant};

use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::{Key, windows::windows};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_plugin_vim::notation::keys;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, lines, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

const WORDS: &str = "  abc def\n  second\nlast\n";
const ROWS: &str = "    one\n  two\n      three\n\tfour\n";
const ONE: &str = "XY";
const CODE: &str = "if (a) {\n    b;\n}";
const LINES: &str = "L1\nL2\n";

/// A row: its name, the file, the keys before the paste, the paste, the
/// keys after it, and the text as Neovim 0.13 leaves it.
type Row = [&'static str; 6];

const TABLE: &[Row] = &[
    ["n-one", WORDS, "w", ONE, "i|<Esc>", "  aX|Ybc def\n  second\nlast\n"],
    [
        "n-code",
        WORDS,
        "w",
        CODE,
        "i|<Esc>",
        "  aif (a) {\n    b;\n|}bc def\n  second\nlast\n",
    ],
    [
        "n-trail",
        WORDS,
        "w",
        LINES,
        "i|<Esc>",
        "  aL1\nL2\n|bc def\n  second\nlast\n",
    ],
    [
        "n-crlf",
        WORDS,
        "w",
        "a\r\nb\rc",
        "i|<Esc>",
        "  aa\nb\n|cbc def\n  second\nlast\n",
    ],
    [
        "n-ctl",
        WORDS,
        "w",
        "p\x1bx:q!\rq\x03\x01\x16r\tt",
        "i|<Esc>",
        "  ap\x1bx:q!\nq\x03\x01\x16r\t|tbc def\n  second\nlast\n",
    ],
    ["n-empty", WORDS, "w", "", "i|<Esc>", "  |abc def\n  second\nlast\n"],
    ["n-nl", WORDS, "w", "\n", "i|<Esc>", "  a\n|bc def\n  second\nlast\n"],
    [
        "n-wide",
        WORDS,
        "w",
        "한글é",
        "i|<Esc>",
        "  a한글|ébc def\n  second\nlast\n",
    ],
    ["n-eol", WORDS, "$", ONE, "i|<Esc>", "  abc defX|Y\n  second\nlast\n"],
    [
        "n-emptyline",
        "\nab\n",
        "",
        CODE,
        "i|<Esc>",
        "if (a) {\n    b;\n|}\nab\n",
    ],
    [
        "n-emptyfile",
        "",
        "",
        " if (a) {\n    b;\n}",
        "i|<Esc>",
        " if (a) {\n    b;\n|}\n",
    ],
    ["n-u", WORDS, "wx", CODE, "u", "  bc def\n  second\nlast\n"],
    ["n-uu", WORDS, "wx", CODE, "uu", "  abc def\n  second\nlast\n"],
    [
        "n-ur",
        WORDS,
        "wx",
        CODE,
        "u<C-r>",
        "  bif (a) {\n    b;\n}c def\n  second\nlast\n",
    ],
    ["n-dot", WORDS, "w", ONE, "j.", "  aXYbc def\n  secXYond\nlast\n"],
    [
        "n-dotcode",
        WORDS,
        "w",
        CODE,
        "G.",
        "  aif (a) {\n    b;\n}bc def\n  second\nlif (a) {\n    b;\n}ast\n",
    ],
    ["n-dot3", WORDS, "w", ONE, "j3.", "  aXYbc def\n  secXYXYXYond\nlast\n"],
    ["n-reg", WORDS, "w\"a", ONE, "i|<Esc>", "  aX|Ybc def\n  second\nlast\n"],
    [
        "n-regkeep",
        WORDS,
        "yy",
        ONE,
        "p",
        " XY abc def\n  abc def\n  second\nlast\n",
    ],
    ["n-op", WORDS, "wd", ONE, "i|<Esc>", "  aXYbc def\n  second\nlast\n"],
    ["n-f", WORDS, "wf", ONE, "i|<Esc>", "  aXYbc def\n  second\nlast\n"],
    ["n-r", WORDS, "wr", ONE, "i|<Esc>", "  iXYbc def\n  second\nlast\n"],
    ["n-m", WORDS, "wm", ONE, "ai|<Esc>", "  aX|Ybc def\n  second\nlast\n"],
    ["n-q", WORDS, "wq", ONE, "aq", "  aXYbc def\n  second\nlast\n"],
    [
        "n-esc",
        WORDS,
        "wd",
        ONE,
        "<Esc>i|<Esc>",
        "  aX|Ybc def\n  second\nlast\n",
    ],
    [
        "n-last",
        WORDS,
        "G$",
        LINES,
        "i|<Esc>",
        "  abc def\n  second\nlastL1\nL2\n|\n",
    ],
    ["i-count", "\n", "3i", ONE, "<Esc>i|<Esc>", "XYXYX|Y\n"],
    ["i-among", "\n", "3ia", ONE, "b<Esc>", "aXYbaXYbaXYb\n"],
    ["i-open", "abc\n", "2o", "X\nY", "<Esc>", "abc\nX\nY\nX\nY\n"],
    ["i-end", "ab\n", "2A", ONE, "<Esc>.", "abXYXYXYXY\n"],
    ["i-moved", "abc\n", "2i", ONE, "<Left>q<Esc>", "XqYabc\n"],
    ["r-count", "abcdefgh\n", "3R", ONE, "<Esc>", "XYcdefgh\n"],
    [
        "i-code",
        WORDS,
        "wi",
        CODE,
        "|<Esc>",
        "  if (a) {\n    b;\n}|abc def\n  second\nlast\n",
    ],
    [
        "i-trail",
        WORDS,
        "wi",
        LINES,
        "|<Esc>",
        "  L1\nL2\n|abc def\n  second\nlast\n",
    ],
    [
        "i-crlf",
        WORDS,
        "wi",
        "a\r\nb\rc",
        "|<Esc>",
        "  a\nb\nc|abc def\n  second\nlast\n",
    ],
    [
        "i-ctl",
        WORDS,
        "wi",
        "p\x1bx:q!\rq\x03\x01\x16r\tt",
        "|<Esc>",
        "  p\x1bx:q!\nq\x03\x01\x16r\tt|abc def\n  second\nlast\n",
    ],
    [
        "i-nul",
        WORDS,
        "wi",
        "a\x00b",
        "|<Esc>",
        "  a\x00b|abc def\n  second\nlast\n",
    ],
    ["i-u", WORDS, "wiab", CODE, "cd<Esc>u", "  abc def\n  second\nlast\n"],
    ["i-uu", WORDS, "wiab", CODE, "cd<Esc>uu", "  abc def\n  second\nlast\n"],
    [
        "i-dot",
        WORDS,
        "wiab",
        ONE,
        "cd<Esc>j.",
        "  abXYcdabc def\n  seconabXYcdd\nlast\n",
    ],
    [
        "i-a",
        WORDS,
        "A",
        CODE,
        "|<Esc>",
        "  abc defif (a) {\n    b;\n}|\n  second\nlast\n",
    ],
    [
        "i-o",
        WORDS,
        "o",
        CODE,
        "|<Esc>",
        "  abc def\n  if (a) {\n    b;\n}|\n  second\nlast\n",
    ],
    [
        "i-reg",
        WORDS,
        "yyjwi",
        ONE,
        "<Esc>p",
        "  abc def\n  XYsecond\n  abc def\nlast\n",
    ],
    [
        "i-ai",
        "    x\n",
        "A",
        CODE,
        "<CR>|<Esc>",
        "    xif (a) {\n    b;\n}\n|\n",
    ],
    ["i-pairs", WORDS, "wi", "(", "|<Esc>", "  (|abc def\n  second\nlast\n"],
    [
        "i-bs",
        WORDS,
        "wiab",
        ONE,
        "<BS><BS><BS><Esc>",
        "  aabc def\n  second\nlast\n",
    ],
    [
        "i-tail",
        WORDS,
        "wi",
        LINES,
        "<BS>|<Esc>",
        "  L1\nL2|abc def\n  second\nlast\n",
    ],
    ["i-autoend", "  x\n", "o", LINES, "<Esc>", "  x\n  L1\nL2\n\n"],
    ["i-openblank", "  x\n", "o", "\n", "<Esc>", "  x\n  \n\n"],
    [
        "i-mark",
        WORDS,
        "wi",
        ONE,
        "<Esc>`[i<lt><Esc>`]i><Esc>",
        "  <>XYabc def\n  second\nlast\n",
    ],
    ["R-one", WORDS, "wR", ONE, "|<Esc>", "  |Yc def\n  second\nlast\n"],
    [
        "R-code",
        WORDS,
        "wR",
        CODE,
        "|<Esc>",
        "  |f (a) {\n    b;\n}\n  second\nlast\n",
    ],
    ["R-lines", WORDS, "wR", "a\nb", "|<Esc>", "  |\nbc def\n  second\nlast\n"],
    ["R-wide", WORDS, "wR", "한글é", "|<Esc>", "  |글é\n  second\nlast\n"],
    ["R-u", WORDS, "wR", ONE, "<Esc>u", "  abc def\n  second\nlast\n"],
    ["R-bs", WORDS, "wR", ONE, "<BS><BS><Esc>", "  XYc def\n  second\nlast\n"],
    [
        "R-long",
        WORDS,
        "wR",
        "0123456789ABC",
        "|<Esc>",
        "  |123456789ABC\n  second\nlast\n",
    ],
    ["R-dot", WORDS, "wR", ONE, "<Esc>j0.", "  XYc def\nXYsecond\nlast\n"],
    ["R-type", WORDS, "wRz", ONE, "q<Esc>", "  zqY def\n  second\nlast\n"],
    ["R-typebs", WORDS, "wRz", ONE, "<BS><Esc>", "  aXY def\n  second\nlast\n"],
    ["v-one", WORDS, "wve", ONE, "i|<Esc>", "  X|Y def\n  second\nlast\n"],
    [
        "v-code",
        WORDS,
        "wve",
        CODE,
        "i|<Esc>",
        "  if (a) {\n    b;\n|} def\n  second\nlast\n",
    ],
    [
        "v-trail",
        WORDS,
        "wve",
        LINES,
        "i|<Esc>",
        "  L1\nL2\n| def\n  second\nlast\n",
    ],
    ["v-empty", WORDS, "wve", "", "i|<Esc>", "  | def\n  second\nlast\n"],
    ["v-u", WORDS, "wve", CODE, "u", "  abc def\n  second\nlast\n"],
    ["v-dot", WORDS, "wve", ONE, "j0.", "  XY def\n XY second\nlast\n"],
    ["v-regkeep", WORDS, "yywve", ONE, "jp", "  XY def\n  seabccond\nlast\n"],
    ["v-eol", WORDS, "wv$", ONE, "i|<Esc>", "  X|Y  second\nlast\n"],
    [
        "v-last",
        WORDS,
        "GV",
        CODE,
        "i|<Esc>",
        "  abc def\n  second\nif (a) {\n    b;\n|}\n",
    ],
    ["v-all", WORDS, "ggVG", CODE, "i|<Esc>", "if (a) {\n    b;\n|}\n"],
    ["v-eolch", WORDS, "$v", ONE, "i|<Esc>", "  abc deX|Y\n  second\nlast\n"],
    ["v-gv", WORDS, "wve", ONE, "gvd", "  def\n  second\nlast\n"],
    ["v-op", WORDS, "wvi", ONE, "wi|<Esc>", "  X|Y def\n  second\nlast\n"],
    ["v-back", WORDS, "$vb", ONE, "i|<Esc>", "  abc X|Y\n  second\nlast\n"],
    ["v-lines", WORDS, "wvj", ONE, "i|<Esc>", "  X|Yecond\nlast\n"],
    [
        "v-linescode",
        WORDS,
        "wvj",
        CODE,
        "i|<Esc>",
        "  if (a) {\n    b;\n|}econd\nlast\n",
    ],
    ["v-single", WORDS, "wv", ONE, "i|<Esc>", "  X|Ybc def\n  second\nlast\n"],
    ["v-emptyl", "\nab\n", "v", ONE, "i|<Esc>", "X|Yab\n"],
    [
        "vmark",
        WORDS,
        "wve",
        ONE,
        "`[i<lt><Esc>`]i><Esc>",
        "  <>XY def\n  second\nlast\n",
    ],
    ["V-one", WORDS, "jV", ONE, "i|<Esc>", "  abc def\nX|Ylast\n"],
    [
        "V-code",
        WORDS,
        "jV",
        CODE,
        "i|<Esc>",
        "  abc def\nif (a) {\n    b;\n|}last\n",
    ],
    ["V-trail", WORDS, "jV", LINES, "i|<Esc>", "  abc def\nL1\nL2\n|last\n"],
    ["V-empty", WORDS, "jV", "", "i|<Esc>", "  abc def\n|last\n"],
    ["V-ind", ROWS, "V", ONE, "i|<Esc>", "X|Y  two\n      three\n\tfour\n"],
    [
        "V-ind2",
        ROWS,
        "jlV",
        ONE,
        "i|<Esc>",
        "    one\n X|Y     three\n\tfour\n",
    ],
    ["V-ind3", ROWS, "$V", ONE, "i|<Esc>", "  twX|Yo\n      three\n\tfour\n"],
    ["V-tab", ROWS, "jjV", ONE, "i|<Esc>", "    one\n  two\nX|Y\tfour\n"],
    ["V-u", ROWS, "jV", CODE, "u", "    one\n  two\n      three\n\tfour\n"],
    ["V-dot", ROWS, "jV", ONE, "G.", "    one\nXY      three\n\tXYfour\n"],
    ["V-empties", "\n\n\n", "V", ONE, "i|<Esc>", "X|Y\n\n"],
    ["B-one", WORDS, "wl<C-v>jl", ONE, "i|<Esc>", "  aX|Y def\n  sond\nlast\n"],
    [
        "B-code",
        WORDS,
        "wl<C-v>jl",
        CODE,
        "i|<Esc>",
        "  aif (a) {\n    b;\n|} def\n  sond\nlast\n",
    ],
    [
        "B-trail",
        WORDS,
        "wl<C-v>jl",
        LINES,
        "i|<Esc>",
        "  aL1\nL2\n| def\n  sond\nlast\n",
    ],
    ["B-u", WORDS, "wl<C-v>jl", ONE, "u", "  abc def\n  second\nlast\n"],
    [
        "B-short",
        "abcdef\nx\nabcdef\n",
        "lll<C-v>jjl",
        ONE,
        "i|<Esc>",
        "abcX|Yf\nx\nabcf\n",
    ],
    ["B-dollar", WORDS, "wl<C-v>j$", ONE, "i|<Esc>", "  aX|Y\n  s\nlast\n"],
    ["B-dot", WORDS, "wl<C-v>jl", ONE, "G.", "  aXY def\n  sond\nlastXY\n"],
    [
        "block-I",
        WORDS,
        "wl<C-v>jI",
        ONE,
        "<Esc>",
        "  aXYbc def\n  sXYecond\nlast\n",
    ],
    ["macro", WORDS, "wqa", ONE, "jq0@a", "  aXYbc def\n XY second\nlast\n"],
    [
        "macro-i",
        WORDS,
        "wqai",
        ONE,
        "<Esc>jq0@a",
        "  XYabc def\nXY  second\nlast\n",
    ],
    ["cmd-one", WORDS, ":s/abc/", ONE, "/<CR>", "  XY def\n  second\nlast\n"],
    [
        "cmd-code",
        WORDS,
        ":s/abc/",
        CODE,
        "/<CR>",
        "  if (a) { def\n  second\nlast\n",
    ],
    ["cmd-run", WORDS, ":", "s/abc/Q/\nd", "<CR>", "  Q def\n  second\nlast\n"],
    ["cmd-up", WORDS, ":", ONE, "<Esc>iz<Esc>", "z  abc def\n  second\nlast\n"],
    [
        "cmd-macro",
        WORDS,
        "wqa:s/abc/",
        ONE,
        "<CR>qj:s/^/abc/<CR>@a",
        "  XY def\nXY  second\nlast\n",
    ],
    [
        "cmd-ctl",
        WORDS,
        ":s/abc/",
        "p\x1bx:q!\rq\x03\x01\x16r\tt",
        "/<CR>",
        "  p\x1bx:q! def\n  second\nlast\n",
    ],
    [
        "cmd-nul",
        WORDS,
        ":s/abc/",
        "a\x00b",
        "/<CR>",
        "  a\x00b def\n  second\nlast\n",
    ],
    [
        "find-one",
        "x\n  XY\nif (a) {\n",
        "/",
        ONE,
        "<CR>i|<Esc>",
        "x\n  |XY\nif (a) {\n",
    ],
    [
        "find-code",
        "x\n  XY\nif (a) {\n",
        "/",
        CODE,
        "<CR>i|<Esc>",
        "x\n  XY\n|if (a) {\n",
    ],
    ["find-n", "x\n XY\n XY\n", "/", ONE, "<CR>ni|<Esc>", "x\n XY\n |XY\n"],
    [
        "find-esc",
        WORDS,
        "/",
        CODE,
        "<Esc>iz<Esc>",
        "z  abc def\n  second\nlast\n",
    ],
    [
        "mark",
        WORDS,
        "w",
        CODE,
        "`[i<lt><Esc>`]i><Esc>",
        "  a<>if (a) {\n    b;\n}bc def\n  second\nlast\n",
    ],
];

struct Scene {
    tui: Tui,
    editor: Rc<Editor>,
    host: Rc<Host>,
    rig: Rig,
}

/// The app's table in the small: the cli buffer by name, or else Vim.
fn table(editor: &Rc<Editor>) -> Table {
    let editor = editor.clone();
    Box::new(move |want| {
        let Want::Named("cli") = want else {
            return Some(("vim".into(), editor.booted()));
        };
        let vim = editor.clone();
        let text = move |number| vim.pasted_text(number);
        Some(("cli".into(), reovim_plugin_cli::pasting(text)))
    })
}

impl Scene {
    fn new(name: &str, text: &str) -> Self {
        Self::of(name, text.as_bytes())
    }

    fn of(name: &str, bytes: &[u8]) -> Self {
        let rig = Rig::new(name);
        rig.file("f", bytes);
        let editor = Editor::new();
        let host = rig.searching(None);
        let table = table(&editor);
        let tui = opened(&host, table, Clip::none(), "", Some("f"), None);
        let tui = tui.unwrap();
        let mut scene = Self { tui, editor, host, rig };
        typed(&mut scene.tui, "gg0");
        scene
    }

    fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.tui.key(self.editor.keep_paste(&text)).unwrap();
    }

    fn windows<T, F>(&self, run: F) -> Result<T, Error>
    where
        F: FnOnce(&mut windows::Call<'_, &dyn Calls>) -> Result<T, Error>,
    {
        let ctx = self.host.own();
        let manager = cell::resolve(&ctx, ROOT, "/self/dev/windows")?;
        let h = ctx.open(manager, Rights::READ.union(Rights::WRITE))?;
        let mut calls: &dyn Calls = &ctx;
        let result = run(&mut windows::Call(&mut calls, h));
        ops::close(&ctx, h)?;
        result
    }

    /// `typed`, a paste for each `*`, all there before the first is run.
    fn at_once(&mut self, typed: &str, paste: &str) {
        let mut typed = keys(typed).unwrap();
        for key in typed.iter_mut().filter(|key| **key == Key::Char('*')) {
            *key = self.editor.keep_paste(paste);
        }
        let codes = typed.iter().flat_map(|key| key.code().to_le_bytes());
        let ctx = self.host.own();
        let keyboard = "/self/dev/input/keyboard";
        let keyboard = cell::resolve(&ctx, ROOT, keyboard).unwrap();
        ops::put(&ctx, keyboard, codes.collect()).unwrap();
        for _ in 0..50 {
            self.tui.tick().unwrap();
        }
    }
}

/// The rows that end in another text.
fn wrong(rows: &[Row]) -> Vec<String> {
    let mut wrong = Vec::new();
    for [name, file, before, paste, after, wanted] in rows {
        let mut scene = Scene::new(&format!("pasted-{name}"), file);
        typed(&mut scene.tui, before);
        scene.paste(paste);
        typed(&mut scene.tui, after);
        let mut text = scene.editor.text();
        if !text.ends_with('\n') {
            // As it is written.
            text.push('\n');
        }
        if text != *wanted {
            wrong.push(format!("{name}: {text:?}, not {wanted:?}"));
        }
    }
    wrong
}

#[test]
fn a_paste_goes_in_as_neovim_puts_it() {
    let mut parts = Vec::new();
    for rows in TABLE.chunks(TABLE.len().div_ceil(8)) {
        parts.push(std::thread::spawn(|| wrong(rows)));
    }
    let wrong: Vec<_> =
        parts.into_iter().flat_map(|part| part.join().unwrap()).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// It goes in where the command ends. Neovim drops it after an operator
/// and its motion.
#[test]
fn a_paste_behind_half_a_command_waits_for_its_end() {
    for (before, after, wanted) in [
        ("wd", "w", "  dXYef\n"),
        ("wc", "w!<Esc>", "  XY! def\n"),
        ("wd", "<Esc>", "  aXYbc def\n"),
        ("w3", "x", "   XYdef\n"),
    ] {
        let mut scene = Scene::new("pasted-behind", "  abc def\n");
        typed(&mut scene.tui, before);
        scene.paste("XY");
        assert_eq!(scene.editor.text(), "  abc def\n", "{before}");
        typed(&mut scene.tui, after);
        assert_eq!(scene.editor.text(), wanted, "{before} {after}");
    }
}

/// A macro has run before the paste goes in, wherever among its two keys
/// that came: `*` is a paste. The texts are as Neovim leaves them.
#[test]
fn a_paste_goes_in_behind_the_keys_of_a_macro() {
    for (keys, wanted) in [
        ("@*a", "cdef!!XY\n"),
        ("@a*", "cdef!!XY\n"),
        ("@**a", "cdef!!XYXY\n"),
        ("@*a*", "cdef!!XYXY\n"),
        ("@*ax", "cdef!!X\n"),
        ("2@*a", "cdef!!XY\n"),
    ] {
        let mut scene = Scene::new("pasted-fed", "abcdef\n");
        typed(&mut scene.tui, "qaxA!<Esc>q0");
        for key in keys.split_inclusive(|_| true) {
            scene.at_once(key, "XY");
        }
        assert_eq!(scene.editor.text(), wanted, "{keys}");
        let mut scene = Scene::new("pasted-fed-at-once", "abcdef\n");
        typed(&mut scene.tui, "qaxA!<Esc>q0");
        scene.at_once(keys, "XY");
        assert_eq!(scene.editor.text(), wanted, "{keys}, once");
    }
}

/// A key that ends in another window or tab is run once, and the paste goes
/// in there. The keys that follow show the cursor and that none waits.
#[test]
fn a_paste_behind_a_window_or_tab_command_goes_in_where_it_ends() {
    const PUT: &str = "aX|Yb\n";
    let two = "<C-w>s";
    let tabs = ":tab split<CR>";
    for (first, half, end, wanted) in [
        ("", "<C-w>", "s", PUT),
        ("", "<C-w>", "v", PUT),
        (two, "<C-w>", "c", PUT),
        (two, "<C-w>", "q", PUT),
        (two, "<C-w>", "w", PUT),
        (two, "<C-w>", "o", PUT),
        (tabs, "g", "t", PUT),
        (tabs, "g", "T", PUT),
        ("", "<C-w>", "c", PUT),
    ] {
        let after = format!("{end}i|<Esc>");
        let mut scene = Scene::new("pasted-window", "ab\n");
        typed(&mut scene.tui, &format!("{first}{half}"));
        scene.paste("XY");
        typed(&mut scene.tui, &after);
        assert_eq!(scene.editor.text(), wanted, "{first} {half} {end}");
        let mut scene = Scene::new("pasted-window-at-once", "ab\n");
        typed(&mut scene.tui, first);
        scene.at_once(&format!("{half}*{after}"), "XY");
        assert_eq!(scene.editor.text(), wanted, "{first} {half} {end}, once");
    }
}

/// The rows with a prompt of the cli buffer.
fn prompts(scene: &mut Scene) -> Vec<String> {
    let shown = lines(&mut scene.tui).into_iter();
    let prompts = shown.filter(|line| line.contains(" > "));
    prompts.map(|line| line.trim_end().into()).collect()
}

/// The first line goes in at the prompt, and nothing runs.
#[test]
fn a_paste_goes_to_the_line_of_the_cli_buffer() {
    let mut scene = Scene::new("pasted-cli", "ab\n");
    typed(&mut scene.tui, ":cli<CR>");
    scene.paste("help\npwd\n");
    assert_eq!(prompts(&mut scene), ["/module/fs/root > help"]);
    // All typed before the buffer is there.
    let mut scene = Scene::new("pasted-cli-ahead", "ab\n");
    scene.at_once(":cli<CR>*x", "help");
    assert_eq!(prompts(&mut scene), ["/module/fs/root > helpx"]);
}

/// What the cli buffer has said.
fn cli_said(scene: &Scene) -> String {
    let ctx = scene.host.own();
    let said = cell::resolve(&ctx, ROOT, "/self/cli/messages").unwrap();
    String::from_utf8(ops::bytes(&ctx, said).unwrap()).unwrap()
}

/// The newline that ends the paste is no second line.
#[test]
fn a_line_says_how_many_lines_of_a_paste_it_left_out() {
    let more = "only the first of 3 lines went in";
    let mut scene = Scene::new("pasted-more", "ab\n");
    for (open, first) in [(":", "s/ab/one"), ("/", "ab")] {
        typed(&mut scene.tui, open);
        scene.paste(&format!("{first}\n"));
        assert_eq!(scene.editor.message(), "", "{open}");
        typed(&mut scene.tui, &format!("<Esc>{open}"));
        scene.paste(&format!("{first}\nb\r\nc\n"));
        assert_eq!(scene.editor.message(), more, "{open}");
        typed(&mut scene.tui, "<Esc>");
    }
    typed(&mut scene.tui, ":");
    scene.paste("s/ab/one\nb\nc");
    assert_eq!(scene.editor.message(), more);
    typed(&mut scene.tui, "<CR>");
    assert_eq!(scene.editor.text(), "one\n");
    let mut scene = Scene::new("pasted-cli-more", "ab\n");
    typed(&mut scene.tui, ":cli<CR>");
    scene.paste("he\n");
    assert!(!cli_said(&scene).contains("only the first"));
    scene.paste("lp\npwd\nls\n");
    assert!(cli_said(&scene).contains(more), "{}", cli_said(&scene));
    assert_eq!(prompts(&mut scene), ["/module/fs/root > help"]);
}

/// The end of a long line is shown, with the cursor behind it.
#[test]
fn a_long_paste_is_whole_in_the_cli_buffer() {
    let mut scene = Scene::new("pasted-cli-long", "ab\n");
    typed(&mut scene.tui, ":cli<CR>\"");
    scene.paste(&format!("{}END", "y".repeat(70_000)));
    typed(&mut scene.tui, "\"");
    let shown = lines(&mut scene.tui);
    assert!(shown.iter().any(|line| line.contains("yEND\"")), "{shown:?}");
}

/// A line that is run has at most 1 MiB. What the last one printed is far
/// over what one edit of the Buffer takes.
#[test]
fn a_paste_no_cli_line_takes_is_refused_and_the_most_it_takes_runs() {
    let mut scene = Scene::new("pasted-cli-most", "ab\n");
    typed(&mut scene.tui, ":cli<CR>\"");
    scene.paste(&"y".repeat(1 << 20));
    assert_eq!(prompts(&mut scene), ["/module/fs/root > \""]);
    let said = cli_said(&scene);
    assert!(said.contains("E: the paste is too long for this line"), "{said}");
    scene.paste(&"y".repeat((1 << 20) - 2));
    typed(&mut scene.tui, "\"<CR>\"ok\"<CR>");
    let shown = lines(&mut scene.tui);
    assert!(shown.iter().any(|line| line.trim() == "ok"), "{shown:?}");
}

/// The line is as it was before the paste, with the cursor in it, and what
/// just fits goes in.
#[test]
fn a_paste_too_long_for_its_line_is_refused_whole() {
    let said = "E: the paste is too long for this line";
    let text = "  abc\nQa\n";
    let mut scene = Scene::new("pasted-room", text);
    typed(&mut scene.tui, ":s/abc/Qa<Left>");
    scene.paste(&"y".repeat(4089));
    assert_eq!(scene.editor.message(), said);
    typed(&mut scene.tui, "z<CR>");
    assert_eq!(scene.editor.text(), "  Qza\nQa\n");
    typed(&mut scene.tui, "u/Qa<Left>");
    scene.paste(&"y".repeat(1023));
    assert_eq!(scene.editor.message(), said);
    typed(&mut scene.tui, "<CR>");
    assert_eq!(scene.editor.position(), (1, 0));
    typed(&mut scene.tui, "gg:s/abc/Qa<Left>");
    scene.paste(&"y".repeat(4088));
    assert_eq!(scene.editor.message(), "", "it just fits");
}

/// Behind half a command that goes to a window of the cli buffer it goes
/// to the line there, not to the text left behind.
#[test]
fn a_paste_goes_on_to_the_plugin_the_command_ends_in() {
    let mut scene = Scene::new("pasted-cli-window", "ab\n");
    let focused = |scene: &Scene| {
        scene.windows(|call| Ok(call.current()?.window)).unwrap()
    };
    let text = focused(&scene);
    typed(&mut scene.tui, "<C-w>s:cli<CR>");
    assert_ne!(focused(&scene), text, "the new window has the cli buffer");
    let to = windows::Focus { window: text, direction: String::new() };
    scene.windows(|call| call.focus(to)).unwrap();
    typed(&mut scene.tui, "<C-w>");
    scene.paste("help");
    typed(&mut scene.tui, "w");
    assert_eq!(prompts(&mut scene), ["/module/fs/root > help"]);
    assert_eq!(scene.editor.text(), "ab\n");
}

/// The time does not grow with each letter as typed ones do. The limit is
/// far over what it takes, for a machine that does other work.
#[test]
fn a_large_paste_is_one_step() {
    let text = "a row of plain words\n".repeat(50_000);
    for mode in ["", "i"] {
        let mut scene = Scene::new("pasted-large", "ab\n");
        typed(&mut scene.tui, mode);
        let began = Instant::now();
        scene.paste(&text);
        let took = began.elapsed();
        assert!(took < Duration::from_secs(20), "{mode:?}: {took:?}");
        assert_eq!(scene.editor.text().len(), text.len() + 3);
        typed(&mut scene.tui, "<Esc>u");
        assert_eq!(scene.editor.text(), "ab\n");
    }
}

/// What a count makes of a paste is bounded as any one change is.
#[test]
fn a_count_too_large_for_the_paste_is_refused() {
    for (size, count) in [(1 << 20, "9999i"), (8 << 20, "2i")] {
        let text = "x".repeat(size);
        let mut scene = Scene::new("pasted-count", "\n");
        typed(&mut scene.tui, count);
        scene.paste(&text);
        typed(&mut scene.tui, "<Esc>");
        assert_eq!(scene.editor.text().len(), text.len() + 1, "once");
        let said = lines(&mut scene.tui).join("\n");
        let why = "E: count too large: the change is over 15 MiB";
        assert!(said.contains(why), "{said}");
        typed(&mut scene.tui, "u");
        assert_eq!(scene.editor.text(), "\n", "{count}");
    }
}

/// A save that is refused drops what was typed before anybody saw that,
/// a paste behind half of its command too.
#[test]
fn a_refused_save_drops_the_paste_behind_it() {
    let mut scene = Scene::new("pasted-refused", "ab\n");
    typed(&mut scene.tui, "x");
    scene.rig.file("f", b"theirs\n");
    typed(&mut scene.tui, "Z");
    scene.paste("XY");
    typed(&mut scene.tui, "Z");
    assert_eq!(scene.editor.text(), "b\n");
    typed(&mut scene.tui, "x");
    scene.paste("XY");
    assert_eq!(scene.editor.text(), "b\n", "nothing runs until Esc");
    typed(&mut scene.tui, "<Esc>x");
    assert_eq!(scene.editor.text(), "\n", "and it does not come later");
}

/// No byte of such a file is changed, by a paste either.
#[test]
fn a_file_that_is_not_utf8_takes_no_paste() {
    for keys in ["", "i", "R", "v", "V", "<C-v>"] {
        let mut scene = Scene::of("pasted-raw", b"a\xffb\n");
        let shown = scene.editor.text();
        typed(&mut scene.tui, keys);
        scene.paste("XY");
        assert_eq!(scene.editor.text(), shown, "{keys}");
        let said = lines(&mut scene.tui).join("\n");
        assert!(said.contains("not UTF-8"), "{keys}: {said}");
    }
}
