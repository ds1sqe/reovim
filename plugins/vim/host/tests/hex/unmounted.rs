//! A file too large to show, before a view of it is mounted: one line
//! stands for it, and no edit of that line is taken.

use super::Scene;
use reovim_kernel_interface::Rd;
use reovim_plugin_vim::E21;
use reovim_sdk::{cell, ops, walk::ROOT};

const LARGE: u64 = 68_000_000;
const SHOWN: &str = "68000000 bytes; mount a view to inspect\n";

/// Every way to begin or make an edit, each to end in the refusal.
const EDITS: &[&str] = &[
    "x",
    "dd",
    "D",
    "p",
    "P",
    "J",
    "gJ",
    "rz",
    "~",
    "gUU",
    ">>",
    "i",
    "a",
    "I",
    "A",
    "o",
    "O",
    "gi",
    "gI",
    "R",
    "s",
    "S",
    "C",
    "cc",
    "cw",
    "3i",
    "vd",
    "vc",
    "vJ",
    "vrz",
    "V>",
    "Vp",
    "<C-v>I",
    "<C-v>A",
    "<C-v>c",
    "qaxq@a",
    ":s/9/8/<CR>",
    ":s/inspect/look/<CR>",
    ":1d<CR>",
    ":d<CR>",
    ":g/bytes/d<CR>",
    ":g/bytes/s/m/n/<CR>",
];

impl Scene {
    fn mode(&self) -> String {
        let ctx = self.host.own();
        let rd: Rd = cell::resolve(&ctx, ROOT, "/self/vim/mode").unwrap();
        let mode = ops::bytes(&ctx, rd).unwrap();
        String::from_utf8(mode).unwrap().trim().into()
    }

    /// `keys`, a command that begins or makes an edit, are refused.
    fn refuses(&mut self, keys: &str) {
        self.go(keys);
        assert_eq!(self.editor.message(), E21, "{keys}");
        assert_eq!(self.mode(), "normal", "{keys}");
        assert_eq!(self.editor.text(), SHOWN, "{keys}");
    }

    fn resized(&self, bytes: u64) {
        let file = self.rig.dir().join("f");
        let file = std::fs::File::options().write(true).open(file).unwrap();
        file.set_len(bytes).unwrap();
    }

    fn length(&self, name: &str) -> u64 {
        std::fs::metadata(self.rig.dir().join(name)).unwrap().len()
    }
}

#[test]
fn every_edit_is_refused_in_words_and_no_insert_begins() {
    let mut scene = Scene::sized("unmounted-edits", LARGE, false);
    for keys in EDITS {
        scene.go("0");
        scene.refuses(keys);
    }
    // Nothing of them is kept: not for `.`, nor for a register.
    scene.go(".");
    assert_eq!(scene.editor.message(), "");
    assert_eq!(scene.mode(), "normal");
    scene.go("u");
    assert_eq!(scene.editor.message(), "Already at oldest change");
    assert_eq!(scene.editor.text(), SHOWN);
}

#[test]
fn a_refused_edit_leaves_writing_loading_and_the_hex_view() {
    let mut scene = Scene::sized("unmounted-others", LARGE, false);
    scene.refuses("i");
    scene.go(":w copy<CR>");
    assert_eq!(scene.length("copy"), LARGE);
    for command in [":w<CR>", ":w!<CR>", ":e<CR>", ":e!<CR>"] {
        scene.go(command);
        assert_ne!(scene.editor.message(), E21, "{command}");
        assert_eq!(scene.editor.text(), SHOWN, "{command}");
        assert_eq!(scene.length("f"), LARGE, "{command}");
    }
    scene.refuses("R");
    scene.go(":mount hex<CR>");
    scene.go("10lrB");
    assert_eq!(scene.source_byte(0), 0xb0);
    scene.go(":umount<CR>");
    scene.refuses("i");
}

#[test]
fn what_a_window_shows_decides_when_the_file_crosses_the_limit() {
    // The line stays, and says so, though the file is small now.
    let mut scene = Scene::sized("unmounted-shrunk", LARGE, false);
    scene.resized(6);
    scene.go(":e!<CR>");
    let shown = "6 bytes; mount a view to inspect\n";
    assert_eq!(scene.editor.text(), shown);
    scene.go("i");
    assert_eq!(scene.editor.message(), E21);
    assert_eq!(scene.mode(), "normal");
    assert_eq!(scene.editor.text(), shown);
    // The text stays, and takes edits, though the file is large now.
    let mut scene = Scene::sized("unmounted-grown", 3, false);
    scene.resized(LARGE);
    scene.go(":e!<CR>");
    assert!(scene.editor.message().contains("too large"));
    scene.go("ia<Esc>");
    assert_eq!(scene.editor.text(), "a\0\0\0");
}
