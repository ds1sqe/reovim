//! What a person reads on the screen when another Client changed a file.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{self, Clip, Table};
use reovim_client_region::messages;
use reovim_client_tui::Tui;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, finish_write_since, frame, save_state, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

struct Vi {
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Vi {
    fn open(rig: &Rig) -> Self {
        let host = rig.utilities();
        let editor = Editor::new();
        let vim = editor.clone();
        let table: Table =
            Box::new(move |_| Some(("vim".into(), vim.booted())));
        let dev =
            dev::boot(&host, table, Clip::none(), "", Some("a"), None, "")
                .unwrap();
        for (name, plugin) in [
            ("minibuffer", reovim_plugin_minibuffer::boot()),
            ("statusline", reovim_plugin_statusline::boot()),
            ("notifications", reovim_plugin_notifications::boot()),
        ] {
            host.load(name, plugin.module, plugin.drivers).unwrap();
        }
        let mut tui = Tui::open(host.clone(), dev).unwrap();
        frame(&mut tui);
        Self { host, editor, tui }
    }

    fn go(&mut self, keys: &str) {
        let before = save_state(&self.host).map_or(0, |s| s.sequence);
        typed(&mut self.tui, keys);
        finish_write_since(&self.host, &mut self.tui, before);
    }

    /// The whole screen, for a word is drawn over the text.
    fn row(&mut self) -> String {
        let drawn = frame(&mut self.tui);
        format!(
            "{}
{}",
            drawn.lines.join(
                "
"
            ),
            drawn.status
        )
    }

    fn said(&self, word: &str) -> usize {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let all = messages::parse(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        all.iter().filter(|m| m.text.starts_with(word)).count()
    }
}

fn two(name: &str) -> (Rig, Vi, Vi) {
    let rig = Rig::new(name);
    rig.file("a", b"abc\n");
    rig.file("b", b"ghi\n");
    let (vi, peer) = (Vi::open(&rig), Vi::open(&rig));
    (rig, vi, peer)
}

/// Drawn from the messages the editor sends, as in a terminal.
#[test]
fn every_way_back_to_a_file_draws_the_warning_once() {
    for (n, way) in [
        ":e a<CR>",
        ":e! a<CR>",
        ":e #<CR>",
        ":b #<CR>",
        ":bprevious<CR>",
        ":split a<CR>",
        ":tabnew a<CR>",
        "<C-^>",
        "<C-o>",
    ]
    .iter()
    .enumerate()
    {
        let (_rig, mut vi, mut peer) = two(&format!("peer-row-{n}"));
        vi.go("GoMINE<Esc>:e b<CR>");
        peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
        vi.go(way);
        assert_eq!(vi.editor.text(), "abc\nMINE\n", "{way}");
        let row = vi.row();
        assert!(row.contains("W12: changed in another"), "{way}: {row}");
        assert_eq!(vi.said("W12"), 1, "{way}");
    }
}

/// A file closed in two other tabs leaves the kept one there.
#[test]
fn a_file_put_into_other_tabs_is_named_on_the_row() {
    let (rig, mut vi, mut peer) = two("peer-row-tabs");
    rig.file("c", b"jkl\n");
    vi.go("GoMINE<Esc>:e b<CR>:tabnew b<CR>:tabnew c<CR>");
    peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
    vi.go(":bd b<CR>");
    assert_eq!(vi.editor.text(), "jkl\n");
    let row = vi.row();
    assert!(row.contains("W12: \"a\" changed in another"), "{row}");
    assert_eq!(vi.said("W12"), 1);
}

#[test]
fn a_refused_quit_is_said_once() {
    let (_rig, mut vi, mut peer) = two("peer-e162");
    vi.go("GoMINE<Esc>:e b<CR>");
    peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
    vi.go(":qa<CR>");
    assert!(vi.row().contains("E162"), "{}", vi.row());
    assert_eq!((vi.said("E162"), vi.said("W12")), (1, 0));
}

/// Text of another Client this editor has not shown.
#[test]
fn every_quit_that_is_refused_for_another_client_says_so_once() {
    for (n, keys) in ["ZZ", ":x<CR>", ":q<CR>", ":qa<CR>"].iter().enumerate() {
        let (_rig, mut vi, mut peer) = two(&format!("peer-e37-{n}"));
        vi.editor.runs_server(true);
        peer.go("ggOPEER<Esc>");
        vi.go(keys);
        let row = vi.row();
        assert!(row.contains("by another Client: \"a\""), "{keys}: {row}");
        assert_eq!(vi.said("E37"), 1, "{keys}");
    }
}

/// Somebody who typed nothing sees the other Client's text each time,
/// saved or not, and is neither warned nor held back. `[+]` tells which.
#[test]
fn a_reader_follows_every_edit_of_another_client() {
    for saves in ["", ":w<CR>"] {
        let (_rig, mut vi, mut peer) = two(&format!("peer-r{}", saves.len()));
        vi.go(":e b<CR>");
        peer.go(&format!("ggOONE<Esc>{saves}"));
        for (n, way) in
            ["<C-^>", ":e a<CR>", ":split a<CR>", ":b #<CR>"].iter().enumerate()
        {
            vi.go(way);
            assert_eq!(vi.editor.text(), peer.editor.text(), "{way}{saves}");
            let row = vi.row();
            let mark = row.contains("[+]");
            assert_eq!(mark, saves.is_empty(), "{way}{saves}: {row}");
            // What was unsaved when it was read can be saved since.
            peer.go(":w<CR>");
            vi.go(":e b<CR>");
            assert_eq!(vi.editor.text(), "ghi\n", "{way}: {}", vi.row());
            peer.go(&format!("ggOMORE{n}<Esc>{saves}"));
        }
        // `:e` of text that is not in the file does say so.
        vi.go(if saves.is_empty() { "<C-^>" } else { "<C-^>:e<CR>" });
        assert_eq!(vi.editor.text(), peer.editor.text());
        assert_eq!((vi.said("W12"), vi.said("E37")), (0, 0));
        // An own edit on their text is one, and so is what `u` leaves
        // once the file holds more.
        vi.go("GoMINE<Esc>");
        assert!(vi.row().contains("[+]"), "{}", vi.row());
        vi.go(":w<CR>u:e<CR>");
        assert_eq!(vi.said("E37"), 1);
    }
}
