//! A file that another Client of the same server changed, shown again.

mod common;

use std::rc::Rc;

use common::completed;
use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_api::{draft, open, windows::windows};
use reovim_client_region::messages;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, SaveSource, opened, said, status, typed};
use reovim_sdk::{cell, ops, walk::ROOT};

const W12: &str =
    "W12: changed in another Client. :w! keeps mine, :e! takes theirs";
const THEIRS: &str = "PEER\nabc\ndef\n";
const MINE: &str = "abc\ndef\nMINE\n";

struct Vi {
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Vi {
    fn open(rig: &Rig) -> Self {
        let host = rig.utilities();
        let editor = Editor::new();
        let held = editor.clone();
        let table: Table =
            Box::new(move |_| Some((String::from("vim"), held.booted())));
        let mut tui =
            opened(&host, table, Clip::none(), "", Some("a"), None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { host, editor, tui }
    }

    fn go(&mut self, keys: &str) {
        completed(&self.host, &mut self.tui, keys);
    }

    /// Every warning sent to the status row.
    fn warned(&self) -> Vec<String> {
        let ctx = self.host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
        let all = messages::parse(&ops::bytes(&ctx, rd).unwrap()).unwrap();
        let texts = all.into_iter().map(|m| m.text);
        texts.filter(|text| text.starts_with(['E', 'W', 'o'])).collect()
    }
}

/// Whether an edit of `vi` waits for the Server.
fn pending(vi: &Vi) -> bool {
    let ctx = vi.host.own();
    let mut calls: &dyn Calls = &ctx;
    let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").unwrap();
    let h = ctx.open(draft, Rights::READ).unwrap();
    draft::Call(&mut calls, h).status().unwrap().pending
}

/// Two Clients on `a`: this one has the mark `A` on its second line, and
/// the other has added a line above it, saved or not.
fn two(rig: &Rig, saved: bool) -> (Vi, Vi) {
    rig.file("a", b"abc\ndef\n");
    rig.file("b", b"ghi\n");
    let (mut vi, mut peer) = (Vi::open(rig), Vi::open(rig));
    vi.go("mAj");
    peer.go(if saved { "ggOPEER<Esc>:w<CR>" } else { "ggOPEER<Esc>" });
    (vi, peer)
}

const HERE: [&str; 8] = [
    ":e<CR>",
    ":e a<CR>",
    ":e! a<CR>",
    ":split<CR>",
    ":split a<CR>",
    ":vsplit a<CR>",
    ":tabnew a<CR>",
    ":checktime<CR>",
];

const AWAY: [&str; 10] = [
    ":e a<CR>",
    ":e! a<CR>",
    ":e #<CR>",
    ":b 0<CR>",
    ":bprevious<CR>",
    ":split a<CR>",
    ":tabnew a<CR>",
    "<C-^>",
    "<C-o>",
    "'A",
];

/// Every way to show `a`, from `a` itself and from another file.
fn ways() -> impl Iterator<Item = (&'static str, &'static str)> {
    let here = HERE.into_iter().map(|way| ("", way));
    here.chain(AWAY.into_iter().map(|way| (":e b<CR>", way)))
}

const UNSAVED: &str = "W12: unsaved edits elsewhere: :e! drops them";

#[test]
fn every_way_to_show_a_file_loads_the_text_of_another_client() {
    for saved in [true, false] {
        for (n, (away, way)) in ways().enumerate() {
            let case = format!("{away}{way} saved {saved}");
            let rig = Rig::new(&format!("peer-load-{saved}-{n}"));
            let (mut vi, _peer) = two(&rig, saved);
            vi.go(away);
            vi.go(way);
            assert_eq!(vi.editor.text(), THEIRS, "{case}");
            let said = said(&mut vi.tui);
            // Only `:e` of the shown file asks for what is on the disk.
            let reads = !saved && away.is_empty() && way.starts_with(":e");
            assert_eq!(said == UNSAVED, reads, "{case}: {said}");
            assert_eq!(said.contains("W12"), reads, "{case}: {said}");
            // An edit on top of theirs is current again.
            vi.go("GoNEXT<Esc>:w<CR>");
            assert_eq!(rig.disk("a"), b"PEER\nabc\ndef\nNEXT\n", "{case}");
        }
    }
}

#[test]
fn every_way_to_show_a_file_keeps_own_edits_and_says_so() {
    for (n, (away, way)) in ways().enumerate() {
        if away.is_empty() && way == ":e! a<CR>" {
            continue;
        }
        let case = format!("{away}{way}");
        let rig = Rig::new(&format!("peer-keep-{n}"));
        let (mut vi, _peer) = two(&rig, true);
        vi.go("GoMINE<Esc>");
        vi.go(away);
        vi.go(way);
        assert_eq!(vi.editor.text(), MINE, "{case}");
        let said = said(&mut vi.tui);
        assert!(said.starts_with("W12"), "{case}: {said}");
        assert_eq!(rig.disk("a"), THEIRS.as_bytes(), "{case}");
    }
}

#[test]
fn opening_the_shown_file_warns_until_it_is_forced() {
    let rig = Rig::new("peer-forced");
    let (mut vi, _peer) = two(&rig, true);
    vi.go("GoMINE<Esc>:e a<CR>");
    assert_eq!(
        (vi.editor.text().as_str(), said(&mut vi.tui)),
        (MINE, W12.into())
    );
    vi.go(":e! a<CR>");
    assert_eq!(vi.editor.text(), THEIRS);
}

#[test]
fn a_look_at_every_file_names_the_one_another_client_changed() {
    let rig = Rig::new("peer-checktime");
    let (mut vi, _peer) = two(&rig, true);
    vi.go(":e b<CR>:checktime<CR>");
    assert_eq!(said(&mut vi.tui), "\"a\" changed in another Client, reloaded");
    assert_eq!(vi.editor.text(), "ghi\n");
    vi.go(":checktime<CR>");
    assert_eq!(said(&mut vi.tui), "", "nothing changed since");
}

#[test]
fn a_loaded_text_keeps_the_line_and_reaches_every_window() {
    let rig = Rig::new("peer-windows");
    let (mut vi, mut peer) = two(&rig, true);
    vi.go(":split<CR>");
    assert!(status(&mut vi.tui).contains(" 2:1 "), "{}", status(&mut vi.tui));
    peer.go("ggOTWO<Esc>:w<CR>");
    vi.go(":vsplit<CR>");
    for _ in 0..3 {
        assert_eq!(vi.editor.text(), format!("TWO\n{THEIRS}"));
        vi.go("<C-w>w");
    }
}

#[test]
fn a_switch_does_not_look_at_the_disk() {
    let rig = Rig::new("peer-disk");
    rig.file("a", b"abc\n");
    rig.file("b", b"ghi\n");
    let mut vi = Vi::open(&rig);
    vi.go(":e b<CR>");
    rig.file("a", b"other program\n");
    vi.go("<C-^>");
    assert_eq!(vi.editor.text(), "abc\n");
    vi.go("<C-^>:e a<CR>");
    assert_eq!(vi.editor.text(), "other program\n");
}

#[test]
fn an_own_edit_on_its_way_is_no_change_of_another_client() {
    let rig = Rig::new("peer-pending");
    rig.file("a", b"abc\n");
    let mut vi = Vi::open(&rig);
    let scope = vi.host.wire().frame_scope();
    rig.hold_flush(true);
    typed(&mut vi.tui, "x");
    // Only a frame leaves the edit on its way; a split asks for more.
    drop(scope);
    typed(&mut vi.tui, ":split<CR>");
    assert_eq!(said(&mut vi.tui), "");
    typed(&mut vi.tui, ":checktime<CR>");
    assert_eq!(said(&mut vi.tui), "");
    assert!(pending(&vi), "still on its way");
    rig.hold_flush(false);
    for _ in 0..32 {
        vi.host.poll_owned();
        vi.host.serve();
        vi.tui.tick().unwrap();
        vi.tui.frame(80, 24).unwrap();
    }
    vi.go(":w<CR>");
    assert_eq!(rig.disk("a"), b"bc\n");
}

#[test]
fn own_edits_another_client_went_on_from_are_kept_and_said() {
    for way in [
        ":e a<CR>",
        "<C-^>",
        ":split a<CR>",
        ":vsplit a<CR>",
        ":tabnew a<CR>",
        "<C-^>:split<CR>",
    ] {
        let rig = Rig::new("peer-went-on");
        rig.file("a", b"abc\n");
        rig.file("b", b"ghi\n");
        let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
        vi.go("GoMINE<Esc>:e b<CR>");
        peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
        assert_eq!(rig.disk("a"), b"PEER\nabc\nMINE\n", "{way}");
        vi.go(way);
        assert_eq!(vi.editor.text(), "abc\nMINE\n", "{way}");
        let warned = "W12: changed in another Client. :e! takes theirs";
        assert_eq!(said(&mut vi.tui), warned, "{way}");
        // The first is refused once more: it would drop a head this
        // draft never held.
        vi.go(":e!<CR>:e!<CR>");
        assert_eq!(vi.editor.text(), "PEER\nabc\nMINE\n", "{way}");
    }
}

const KEPT: &str = "W12: \"a\" changed in another Client, mine kept";

#[test]
fn a_file_is_shown_while_another_client_saves_it() {
    let rig = Rig::new("peer-saving");
    rig.file("a", b"first\n");
    let source = SaveSource::new(b"abc\ndef\n");
    rig.load("controlled", source.booted()).unwrap();
    let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
    let file = "/module/controlled/file";
    let file = cell::resolve(&vi.host.own(), ROOT, file).unwrap();
    let open = format!(":e rd:{}<CR>", file.0);
    vi.go(&format!("{open}<C-^>"));
    typed(&mut peer.tui, &format!("{open}ggOPEER<Esc>:w<CR>"));
    assert!(source.started(), "{}", said(&mut peer.tui));
    for way in [
        "<C-^>",
        "<C-^>:e #<CR>",
        "<C-^><C-o>",
        "<C-^>:split #<CR>",
        ":split<CR>",
        &format!("<C-^>{open}"),
    ] {
        vi.go(way);
        assert_eq!(vi.editor.text(), THEIRS, "{way}: {:?}", vi.warned());
        assert_eq!(vi.warned(), [""; 0], "{way}");
    }
    vi.go(":e<CR>");
    assert_eq!(vi.editor.text(), THEIRS);
    assert_eq!(vi.warned(), [UNSAVED]);
    assert!(source.started(), "the save still runs");
    source.complete(Ok(()));
}

#[test]
fn a_window_that_is_not_active_names_the_file_it_kept() {
    let rig = Rig::new("peer-tree");
    rig.file("a", b"abc\ndef\n");
    rig.file("b", b"ghi\n");
    let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
    let tree = reovim_plugin_explorer::provider();
    vi.host.load("directories", tree.module, tree.drivers).unwrap();
    let list = cell::resolve(&vi.host.own(), ROOT, "/self/directories/list");
    vi.editor.directory_provider(list.unwrap(), None);
    vi.go("GoMINE<Esc>:e b<CR>");
    peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
    vi.go(":ExplorerToggle<CR>");
    assert_ne!(vi.editor.text(), "ghi\n", "the tree is active");
    vi.go(":bd b<CR>");
    assert_eq!(vi.warned(), [KEPT]);
    assert_eq!(said(&mut vi.tui), KEPT);
    vi.go("<C-w>l:split b<CR>");
    assert_eq!(vi.editor.text(), "ghi\n");
    assert_eq!(vi.warned(), [KEPT], "nothing is said over another file");

    // The same where another program puts the file into such a window.
    let host = vi.host.clone();
    let ctx = host.own();
    let list = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(list, Rights::READ | Rights::WRITE).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let window = windows::Call(&mut calls, h).current().unwrap().window;
    vi.go("<C-w>j:none<CR>");
    let ask = open::Ask {
        target: cell::resolve(&ctx, ROOT, "/module/fs/root/a").unwrap(),
        plugin: "vim".into(),
        name: String::new(),
        line: 0,
        locator: String::new(),
    };
    windows::Call(&mut calls, h).show(windows::Show { window, ask }).unwrap();
    vi.go("j");
    assert_eq!(vi.warned().last().unwrap(), KEPT, "{:?}", vi.warned());
    assert_eq!(vi.warned().len(), 3, "{:?}", vi.warned());
}

#[test]
fn windows_of_other_tabs_that_take_a_kept_file_say_so() {
    let rig = Rig::new("peer-tabs");
    for name in ["a", "b", "c"] {
        rig.file(name, b"abc\ndef\n");
    }
    let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
    vi.go("GoMINE<Esc>:e b<CR>:tabnew b<CR>:tabnew c<CR>");
    peer.go(":e<CR>ggOPEER<Esc>:w<CR>");
    vi.go(":bd b<CR>");
    assert_eq!(vi.warned(), [KEPT]);
    vi.go("gTgT");
    assert_eq!(vi.editor.text(), MINE);
}

#[test]
fn a_view_of_unsaved_text_knows_whose_it_is() {
    let rig = Rig::new("peer-view");
    rig.load("hex", reovim_module_hex::boot("")).unwrap();
    // Theirs: read in a view and left again without a word.
    let (mut vi, mut peer) = two(&rig, false);
    vi.go(":e<CR>:mount hex<CR>");
    assert!(status(&mut vi.tui).contains("[+]"), "{}", status(&mut vi.tui));
    peer.go("ggOMORE<Esc>");
    vi.go(":split<CR>:q<CR>:umount<CR>");
    assert_eq!(vi.editor.text(), peer.editor.text());
    assert!(status(&mut vi.tui).contains("[+]"), "{}", status(&mut vi.tui));
    // Mine: still unsaved in the view and below it.
    vi.go("GoMINE<Esc>:mount hex<CR>");
    assert!(status(&mut vi.tui).contains("[+]"), "{}", status(&mut vi.tui));
    vi.go(":q<CR>");
    assert!(said(&mut vi.tui).starts_with("E37"), "{}", said(&mut vi.tui));
    vi.go(":umount<CR>");
    assert!(status(&mut vi.tui).contains("[+]"), "{}", status(&mut vi.tui));
}

#[test]
fn a_split_from_a_selection_takes_a_shorter_text_of_another_client() {
    for (n, select) in ["G$v", "G$V", "G$<C-v>k"].into_iter().enumerate() {
        let rig = Rig::new(&format!("peer-shorter-{n}"));
        rig.file("a", b"abc\ndef\nghi\n");
        let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
        vi.go(select);
        peer.go(":2,$d<CR>");
        vi.go("<C-w>s");
        assert_eq!(vi.editor.text(), "abc\n", "{select}");
        vi.go("<Esc>x:w<CR>");
        assert_eq!(rig.disk("a").len(), 3, "{select}");
    }
}

#[test]
fn a_split_from_a_selection_leaves_both_ends_on_their_text() {
    // The other Client's change, and the lines moved by it.
    for (n, (keys, by)) in [("ggdd", -1), ("ggOnew<Esc>", 1)].iter().enumerate()
    {
        for (m, select) in ["jjlvjjl", "4jllvkkh"].into_iter().enumerate() {
            let case = format!("{select} {keys}");
            let rig = Rig::new(&format!("peer-ends-{n}-{m}"));
            rig.file("a", b"one\ntwo\nthree\nfour\nfive\nsix\n");
            let (mut vi, mut peer) = (Vi::open(&rig), Vi::open(&rig));
            vi.go(select);
            peer.go(keys);
            vi.go("<C-w>s`<lt>");
            let first = vi.editor.position();
            vi.go("`>");
            let line = |at: usize| at.strict_add_signed(*by);
            let ends = [(line(2), 1), (line(4), 2)];
            assert_eq!([first, vi.editor.position()], ends, "{case}");
        }
    }
}
