//! `upstream`: what a window does where another Client changed its text.

mod common;

use std::rc::Rc;

use common::{cat, completed, one, restless};
use reovim_client::Host;
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use reovim_sdk::{decode, ops};

const TEXT: &str = "one\ntwo\nthree\n";
const W12: &str =
    "W12: changed in another Client. :w! keeps mine, :e! takes theirs";
const DISK: &str = "W12: changed in another Client and on disk. \
     :w! keeps mine, :e! takes theirs";
const SHOWN: &str = "\"f\" now shows another Client's text";
const KEPT: &str =
    "\"f\" keeps mine over another Client's text; u shows theirs";
const OVER: &str = "written over edits elsewhere: u shows them";
const PEER: &str = "PEER\none\ntwo\nthree\n";
const MINE: &str = "one\nM\ntwo\nthree\n";

/// One Client over the file `f`.
struct Side {
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Side {
    fn open(rig: &Rig) -> Self {
        let (host, editor) = (rig.utilities(), Editor::new());
        let table = one(editor.clone());
        let clip = rig.clipping();
        let mut tui = opened(&host, table, clip, "", Some("f"), None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { host, editor, tui }
    }

    fn go(&mut self, keys: &str) {
        completed(&self.host, &mut self.tui, keys);
        self.rest();
    }

    /// `keys` that may end the editor.
    fn leaves(&mut self, keys: &str) -> bool {
        completed(&self.host, &mut self.tui, keys) == Step::Quit(0)
    }

    /// The frames that come with no key.
    fn rest(&mut self) {
        for _ in 0..4 {
            self.tui.tick().unwrap();
        }
    }

    /// What the terminal does with a frame.
    fn paint(&mut self, run: bool) {
        let last = reovim_rig::status(&mut self.tui);
        self.editor.frame_painted(&last, run);
    }

    /// The text on the server.
    fn shared(&self) -> String {
        let ctx = self.host.own();
        let draft = self.tui.over().unwrap();
        let over = ops::lookup(&ctx, draft, "over").unwrap();
        let over = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
        String::from_utf8(ops::bytes(&ctx, over).unwrap()).unwrap()
    }

    fn shows(&self) -> (String, String) {
        (self.editor.text(), self.editor.message())
    }
}

/// The rig, this Client with `upstream` at `value`, and the other one.
fn both(name: &str, value: &str) -> (Rig, Side, Side) {
    let rig = Rig::new(&format!("upstream-{name}"));
    rig.file("f", TEXT.as_bytes());
    rig.file("g", b"other\n");
    let (mut mine, theirs) = (Side::open(&rig), Side::open(&rig));
    mine.go(&format!(":set upstream={value}<CR>l"));
    (rig, mine, theirs)
}

fn pair(text: &str, message: &str) -> (String, String) {
    (text.into(), message.into())
}

#[test]
fn each_client_sets_and_reads_its_own_value() {
    let (_rig, mut mine, mut theirs) = both("value", "follow");
    let read = |side: &Side| cat(&side.host, "options/upstream");
    assert_eq!((&*read(&mine), &*read(&theirs)), ("follow\n", "ask\n"));
    theirs.go(":set upstream=keep<CR>");
    assert_eq!(theirs.editor.message(), "upstream: keep");
    assert_eq!((&*read(&mine), &*read(&theirs)), ("follow\n", "keep\n"));
    mine.go(":set upstream=drop<CR>");
    assert_eq!(mine.editor.message(), "E474: Invalid argument: upstream=drop");
    mine.go(":set upstream&<CR>");
    assert_eq!(read(&mine), "ask\n");
}

#[test]
fn a_window_that_asks_shows_its_text_until_an_edit_is_refused() {
    let (_rig, mut mine, mut theirs) = both("ask", "ask");
    theirs.go("ggOnew<Esc>:w<CR>");
    mine.rest();
    assert_eq!(mine.shows(), pair(TEXT, ""));
    mine.go("x");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", W12));
}

#[test]
fn a_window_that_follows_shows_each_edit_and_keeps_its_place() {
    let (rig, mut mine, mut theirs) = both("follow", "follow");
    mine.go("jj");
    theirs.go("ggOnew<Esc>");
    mine.rest();
    assert_eq!(mine.shows(), pair("new\none\ntwo\nthree\n", SHOWN));
    assert_eq!(mine.editor.position(), (3, 1), "the cursor is on its line");
    let rows = reovim_rig::lines(&mut mine.tui);
    assert!(rows.iter().any(|row| row.contains("new")), "{rows:?}");
    // Once until a key is typed here.
    theirs.go("ddOmore<Esc>:w<CR>");
    mine.rest();
    assert_eq!(mine.shows(), pair("more\none\ntwo\nthree\n", SHOWN));
    let said = cat(&mine.host, "messages");
    assert_eq!(said.matches(SHOWN).count(), 1, "{said}");
    // It is saved: an edit here is an ordinary one on top.
    mine.go("x:w<CR>");
    assert_eq!(rig.disk("f"), b"more\none\ntwo\ntree\n");
}

#[test]
fn an_edit_of_its_own_is_never_followed_over() {
    let (_rig, mut mine, mut theirs) = both("own", "follow");
    mine.go("x");
    theirs.go(":e<CR>GOnew<Esc>");
    mine.rest();
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", ""));
    // Its own text again, and then theirs: nothing is left to lose.
    mine.go("~");
    assert_eq!(mine.shows(), pair("oE\ntwo\nthree\n", W12));
    mine.rest();
    assert_eq!(mine.shows(), pair("oE\ntwo\nthree\n", W12));
}

#[test]
fn an_edit_typed_before_their_text_is_shown_is_asked() {
    let (_rig, mut mine, mut theirs) = both("race", "follow");
    theirs.go("ggOnew<Esc>");
    mine.go("x");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", W12));
}

#[test]
fn an_undo_typed_before_their_text_is_shown_shows_it_instead() {
    let (_rig, mut mine, mut theirs) = both("undo", "follow");
    theirs.go("ggOnew<Esc>");
    mine.go("u");
    let shown = "new\none\ntwo\nthree\n";
    assert_eq!(mine.shows(), pair(shown, SHOWN));
    theirs.rest();
    assert_eq!(theirs.editor.text(), shown, "their edit is not undone");
}

#[test]
fn nothing_is_followed_inside_a_command() {
    for (open, close) in [
        ("i", "<Esc>"),
        ("v", "<Esc>"),
        ("d", "<Esc>"),
        ("2", "<Esc>"),
        ("<Space>", "<Esc>"),
        (":se", "<Esc>"),
    ] {
        let (_rig, mut mine, mut theirs) = both("open", "follow");
        mine.go(open);
        theirs.go("ggOnew<Esc>");
        mine.rest();
        assert_eq!(mine.editor.text(), TEXT, "{open}");
        mine.go(close);
        assert_eq!(mine.editor.text(), "new\none\ntwo\nthree\n", "{open}");
    }
}

#[test]
fn a_window_beside_the_focused_one_follows_too() {
    let (_rig, mut mine, mut theirs) = both("beside", "follow");
    mine.go(":split g<CR>");
    assert_eq!(mine.editor.text(), "other\n");
    theirs.go("ggOnew<Esc>");
    mine.rest();
    assert_eq!(mine.shows(), pair("other\n", SHOWN));
    mine.go("<C-w>w");
    assert_eq!(mine.editor.text(), "new\none\ntwo\nthree\n");
}

#[test]
fn a_write_of_all_files_leaves_what_only_another_client_changed() {
    let (rig, mut mine, mut theirs) = both("all", "follow");
    theirs.go("ggOnew<Esc>");
    mine.rest();
    for keys in [":wa<CR>", ":split g<CR>:wa<CR>"] {
        mine.go(keys);
        assert_eq!(rig.disk("f"), TEXT.as_bytes(), "{keys}");
    }
    // With an edit of its own the file is its own to write.
    mine.go("<C-w>wGx:wa<CR>");
    assert_eq!(rig.disk("f"), b"new\none\ntwo\ntree\n");
    theirs.go(":e!<CR>ggOmore<Esc>");
    mine.rest();
    mine.go(":wa<CR>");
    assert_eq!(rig.disk("f"), b"new\none\ntwo\ntree\n");
    mine.go(":w<CR>");
    assert_eq!(rig.disk("f"), b"more\nnew\none\ntwo\ntree\n");
}

/// The text is lost with the last editor that holds it, so that one asks.
#[test]
fn a_followed_text_is_asked_about_where_nobody_else_holds_it() {
    for gone in [false, true] {
        for keys in [":q<CR>", ":qa<CR>", ":wqa<CR>"] {
            let (rig, mut mine, mut theirs) = both("leave", "follow");
            theirs.go("ggOnew<Esc>");
            mine.rest();
            assert_eq!(mine.editor.message(), SHOWN);
            gone.then(|| rig.end(1));
            assert_eq!(mine.leaves(keys), !gone, "{keys} {gone}");
            assert_eq!(rig.disk("f"), TEXT.as_bytes(), "{keys} {gone}");
            let said = mine.editor.message();
            assert_eq!(said.starts_with("E37"), gone, "{keys} {gone} {said}");
        }
    }
}

/// The text waits for the selection to end, or the split takes it.
#[test]
fn a_split_from_a_selection_follows_a_shorter_text() {
    for select in ["G$v", "G$V", "G$<C-v>k"] {
        let (rig, mut mine, mut theirs) = both("shorter", "follow");
        mine.go(select);
        theirs.go(":2,$d<CR>");
        mine.rest();
        assert_eq!(mine.editor.text(), TEXT, "{select}");
        mine.go("<C-w>s");
        assert_eq!(mine.editor.text(), "one\n", "{select}");
        mine.go("<Esc>x:w<CR>");
        assert_eq!(rig.disk("f").len(), 3, "{select}");
    }
}

#[test]
fn an_undo_brings_back_what_a_client_that_keeps_has_replaced() {
    let (_rig, mut mine, mut theirs) = both("pair", "follow");
    theirs.go(":set upstream=keep<CR>");
    mine.go("ggOnew<Esc>:w<CR>");
    theirs.go("x");
    mine.rest();
    assert_eq!(mine.shows(), pair("ne\ntwo\nthree\n", SHOWN));
    mine.go("u");
    assert_eq!(mine.editor.text(), "new\none\ntwo\nthree\n");
}

#[test]
fn a_save_by_the_other_client_clears_the_mark_of_a_change() {
    let (_rig, mut mine, mut theirs) = both("mark", "follow");
    mine.go("x");
    assert!(reovim_rig::status(&mut mine.tui).contains("[+]"));
    theirs.go(":e<CR>:w<CR>");
    mine.rest();
    let status = reovim_rig::status(&mut mine.tui);
    assert!(!status.contains("[+]"), "{status}");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", ""));
}

#[test]
fn a_mounted_view_is_asked_under_every_value() {
    for value in ["follow", "keep"] {
        let (rig, mut mine, mut theirs) = both("hex", value);
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        mine.go(":mount hex<CR>");
        let before = mine.editor.text();
        assert!(before.starts_with("00000000: 6f"), "{before}");
        theirs.go("rX");
        mine.rest();
        assert_eq!(mine.shows().0, before, "{value}");
        mine.go("10lrA");
        let said = mine.editor.message();
        assert!(said.starts_with("W12: changed in"), "{value}: {said}");
        theirs.rest();
        assert_eq!(theirs.editor.text(), "Xne\ntwo\nthree\n", "{value}");
        // The edit goes with the last window of the view, so of two that
        // would close together neither does.
        let edited = mine.editor.text();
        for (layout, close) in [
            (":split<CR>:split g<CR>", ":only<CR>"),
            (":only<CR>:split<CR>:tabnew g<CR>gt", ":tabclose<CR>"),
        ] {
            mine.go(layout);
            mine.go(close);
            let said = mine.editor.message();
            assert!(said.starts_with("W12: "), "{value} {close}: {said}");
            mine.go("<C-w>j");
            assert_eq!(mine.editor.text(), edited, "{value} {close}");
        }
    }
}

#[test]
fn a_refused_edit_that_is_kept_leaves_their_text_one_undo_away() {
    let (rig, mut mine, mut theirs) = both("keep", "keep");
    theirs.go("ggOnew<Esc>");
    mine.rest();
    assert_eq!(mine.shows(), pair(TEXT, ""));
    mine.go("x");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", KEPT));
    theirs.go(":e!<CR>");
    assert_eq!(theirs.editor.text(), "oe\ntwo\nthree\n");
    mine.go("ihello <Esc>:w<CR>");
    assert_eq!(rig.disk("f"), b"ohello e\ntwo\nthree\n");
    mine.go("uu");
    assert_eq!(mine.editor.text(), "new\none\ntwo\nthree\n");
    mine.go("u");
    assert_eq!(mine.editor.text(), TEXT);
}

#[test]
fn two_clients_that_keep_put_each_edit_over_once() {
    let (_rig, mut mine, mut theirs) = both("two", "keep");
    theirs.go(":set upstream=keep<CR>");
    for _ in 0..3 {
        theirs.go("~");
        mine.go("~");
        assert_eq!(mine.editor.message(), KEPT);
        mine.rest();
        theirs.rest();
    }
    let text = mine.editor.text();
    theirs.go("u");
    assert_eq!(theirs.editor.message(), W12, "a step is no edit to keep");
    mine.rest();
    assert_eq!(mine.editor.text(), text);
}

#[test]
fn a_file_that_another_program_changed_too_is_never_kept_over() {
    let (rig, mut mine, mut theirs) = both("disk", "keep");
    theirs.go("ggOnew<Esc>");
    rig.file("f", b"outside\n");
    mine.go("x");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", DISK));
    mine.go(":w<CR>");
    assert_eq!(rig.disk("f"), b"outside\n");
    // With no other Client in it, the save asks as before.
    let (rig, mut mine, _theirs) = both("disk-alone", "keep");
    rig.file("f", b"outside\n");
    mine.go("x:w<CR>");
    let said = mine.editor.message();
    assert!(said.contains("changed since reading it"), "{said}");
    assert_eq!(rig.disk("f"), b"outside\n");
}

#[test]
fn a_file_changed_on_the_disk_alone_is_not_followed() {
    let (rig, mut mine, _theirs) = both("disk-follow", "follow");
    rig.file("f", b"outside\n");
    mine.rest();
    assert_eq!(mine.shows(), pair(TEXT, ""));
    mine.go(":checktime<CR>");
    assert_eq!(mine.editor.text(), "outside\n");
}

#[test]
fn a_save_typed_with_the_refused_edit_writes_what_is_kept() {
    let (rig, mut mine, mut theirs) = both("save", "keep");
    theirs.go("ggOnew<Esc>");
    mine.go("x:w<CR>");
    assert_eq!(mine.shows(), pair("oe\ntwo\nthree\n", OVER));
    assert_eq!(rig.disk("f"), b"oe\ntwo\nthree\n");
    assert!(cat(&mine.host, "messages").contains(KEPT));
    mine.go("u");
    assert_eq!(mine.editor.text(), "new\none\ntwo\nthree\n");
}

#[test]
fn a_save_right_behind_a_kept_edit_says_what_it_wrote_over() {
    let (rig, mut mine, mut theirs) = both("over", "keep");
    theirs.go("ggOPEER<Esc>:w<CR>");
    assert_eq!(rig.disk("f"), PEER.as_bytes());
    mine.go("oM<Esc>:w<CR>");
    assert_eq!(mine.shows(), pair(MINE, OVER));
    assert_eq!(rig.disk("f"), MINE.as_bytes());
    // Said once: the next save writes over nothing more.
    mine.go("x:w<CR>");
    assert_eq!(mine.editor.message(), "written");
    mine.go("uu:w<CR>");
    assert_eq!(rig.disk("f"), PEER.as_bytes());
}

#[test]
fn a_quit_with_the_save_of_a_kept_edit_stays_once() {
    let ways =
        [(":wq<CR>", OVER), (":x<CR>", OVER), ("ZZ", OVER), (":wq!<CR>", OVER)];
    let all = "\"f\": edits elsewhere replaced, u shows them";
    let ways = ways.into_iter().chain([(":wqa<CR>", all), (":xa<CR>", all)]);
    for (at, (quit, row)) in ways.enumerate() {
        let (rig, mut mine, mut theirs) = both(&format!("quit{at}"), "keep");
        theirs.go("ggOPEER<Esc>:w<CR>");
        assert!(!mine.leaves(&format!("oM<Esc>{quit}")), "{quit}");
        assert_eq!(mine.shows(), pair(MINE, row), "{quit}");
        assert_eq!(rig.disk("f"), MINE.as_bytes(), "{quit}");
        mine.go("u");
        assert_eq!(mine.editor.text(), PEER, "{quit}");
        mine.go("<C-r>");
        assert!(mine.leaves(quit), "{quit} again leaves");
        assert_eq!(rig.disk("f"), MINE.as_bytes(), "{quit}");
    }
}

#[test]
fn a_save_after_their_text_was_shown_writes_over_nothing() {
    for (at, back) in ["u", ":e!<CR>"].into_iter().enumerate() {
        let (rig, mut mine, mut theirs) = both(&format!("back{at}"), "keep");
        theirs.go("ggOPEER<Esc>:w<CR>");
        mine.go("oM<Esc>");
        assert_eq!(mine.shows(), pair(MINE, KEPT));
        mine.go(back);
        assert_eq!(mine.editor.text(), PEER, "{back}");
        assert!(mine.leaves("Gx:wq<CR>"), "{back}");
        assert_eq!(rig.disk("f"), b"PEER\none\ntwo\nhree\n", "{back}");
    }
}

#[test]
fn an_undo_of_a_later_edit_still_leaves_their_text_written_over() {
    let (rig, mut mine, mut theirs) = both("later", "keep");
    theirs.go("ggOPEER<Esc>:w<CR>");
    // The second file has nothing kept: it is written, and the quit of
    // both stays.
    mine.go("oM<Esc>xu:e g<CR>x");
    assert!(!mine.leaves(":wqa<CR>"));
    let row = "\"f\": edits elsewhere replaced, u shows them";
    assert_eq!(mine.shows(), pair("ther\n", row));
    assert_eq!(rig.disk("f"), MINE.as_bytes());
    assert_eq!(rig.disk("g"), b"ther\n");
    assert!(mine.leaves(":wqa<CR>"));
}

#[test]
fn keys_behind_a_quit_that_stays_are_not_run() {
    let (rig, mut mine, mut theirs) = both("behind", "keep");
    theirs.go("ggOPEER<Esc>:w<CR>");
    // Meant for the shell that the quit was to come back to.
    mine.go("oM<Esc>:wq<CR>ddx");
    mine.go("<Esc>");
    assert_eq!(mine.editor.text(), MINE);
    assert_eq!(rig.disk("f"), MINE.as_bytes());
    mine.go("dd");
    assert_eq!(mine.editor.text(), TEXT);
}

/// `f` in a window beside one of `g`, and the keys that leave it.
const LEAVES: [(&str, &str); 7] = [
    (":split g<CR><C-w>j", "<C-w>k"),
    ("", ":split g<CR>"),
    (":split g<CR><C-w>j", ":close<CR>"),
    (":split g<CR><C-w>j", "<C-w>k:only<CR>"),
    (":tabnew g<CR>gt", "gt"),
    (":tabnew g<CR>gt", ":tabclose<CR>"),
    (":tabnew g<CR>gt", "gt:tabonly<CR>"),
];

#[test]
fn an_edit_is_kept_as_its_window_is_left_split_or_closed() {
    for (at, (layout, keys)) in LEAVES.into_iter().enumerate() {
        let (_rig, mut mine, mut theirs) = both(&format!("left{at}"), "keep");
        let case = format!("{layout} {keys}");
        mine.go(layout);
        assert!(layout.is_empty() || mine.editor.text() == TEXT, "{case}");
        theirs.go("ggOPEER<Esc>");
        mine.go(&format!("oM<Esc>{keys}"));
        assert_eq!(mine.editor.text(), "other\n", "{case}");
        let said = cat(&mine.host, "messages");
        assert_eq!(said.matches(KEPT).count(), 1, "{case}: {said}");
        assert!(!said.contains("W12"), "{case}: {said}");
        // The Server has it, and one undo shows theirs.
        theirs.go(":e!<CR>");
        assert_eq!(theirs.editor.text(), MINE, "{case}");
        mine.go(":e f<CR>");
        assert_eq!(mine.editor.text(), MINE, "{case}");
        mine.go("u");
        assert_eq!(mine.editor.text(), PEER, "{case}");
    }
}

#[test]
fn windows_that_follow_close_together_without_a_question() {
    for (at, (layout, keys)) in LEAVES.into_iter().enumerate() {
        let (_rig, mut mine, mut theirs) =
            both(&format!("closed{at}"), "follow");
        let case = format!("{layout} {keys}");
        // Two windows over the text go in one group.
        mine.go(&format!("{layout}:split<CR>"));
        theirs.go("ggOPEER<Esc>");
        mine.go(keys);
        let said = cat(&mine.host, "messages");
        assert!(!said.contains("W12"), "{case}: {said}");
        mine.go(":e f<CR>");
        assert_eq!(mine.editor.text(), PEER, "{case}");
        mine.go(":only<CR>");
        assert_eq!(mine.editor.text(), PEER, "{case}");
        assert!(mine.leaves(":qa<CR>"), "{case}");
    }
}

/// `keep` here, and text of the other Client that is on the disk.
fn saved_there(name: &str) -> (Rig, Side, Side) {
    let (rig, mine, mut theirs) = both(name, "keep");
    theirs.go("ggOPEER<Esc>:w<CR>");
    (rig, mine, theirs)
}

const ALL: &str = "\"f\": edits elsewhere replaced, u shows them";

#[test]
fn a_quit_typed_behind_the_save_of_a_kept_edit_stays_once() {
    for (at, (save, quit, row)) in [
        (":w<CR>", ":q<CR>", OVER),
        (":w<CR>", ":qa<CR>", OVER),
        (":w<CR>", ":x<CR>", OVER),
        (":w<CR>", "ZZ", OVER),
        (":w<CR>", ":wq<CR>", OVER),
        (":w!<CR>", ":q<CR>", OVER),
        (":wa<CR>", ":qa<CR>", ALL),
        (":w<CR>:set nu<CR>", ":q<CR>", OVER),
    ]
    .into_iter()
    .enumerate()
    {
        let (rig, mut mine, _theirs) = saved_there(&format!("behind{at}"));
        let case = format!("{save}{quit}");
        assert!(!mine.leaves(&format!("oM<Esc>{case}")), "{case}");
        assert_eq!(mine.editor.text(), MINE, "{case}");
        let said = cat(&mine.host, "messages");
        assert!(said.trim_end().ends_with(row), "{case}: {said}");
        assert_eq!(rig.disk("f"), MINE.as_bytes(), "{case}");
        mine.go("u");
        assert_eq!(mine.editor.text(), PEER, "{case}");
        mine.go("<C-r>");
        assert!(mine.leaves(quit), "{case}: again");
    }
}

#[test]
fn a_quit_that_drops_everything_leaves_behind_a_kept_edit() {
    for (at, quit) in [":q!<CR>", ":qa!<CR>", "ZQ"].into_iter().enumerate() {
        let (_rig, mut mine, _theirs) = saved_there(&format!("forced{at}"));
        assert!(mine.leaves(&format!("oM<Esc>:w<CR>{quit}")), "{quit}");
    }
}

#[test]
fn a_macro_and_a_mapped_quit_stay_once_too() {
    let (rig, mut mine, mut theirs) = both("macro", "keep");
    // The first `:q` closes a split, so the recording goes on.
    mine.go(":split<CR>qqoM<Esc>:w<CR>:q<CR>qu:w<CR>");
    theirs.go(":e!<CR>ggOPEER<Esc>:w<CR>");
    assert!(!mine.leaves("gg@q"));
    assert_eq!(mine.shows(), pair(MINE, OVER));
    assert_eq!(rig.disk("f"), MINE.as_bytes());
    assert!(mine.leaves(":q<CR>"));

    let (_rig, mut mine, _theirs) = saved_there("mapped");
    mine.go(":bind gw write<CR>:bind gx quit<CR>");
    assert!(!mine.leaves("oM<Esc>gwgx"));
    assert_eq!(mine.shows(), pair(MINE, OVER));
    assert!(mine.leaves("gx"));
}

#[test]
fn a_quit_typed_after_the_row_was_painted_leaves_at_once() {
    let (_rig, mut mine, _theirs) = saved_there("painted");
    assert!(!mine.editor.row_unpainted());
    mine.go("oM<Esc>:w<CR>");
    assert!(mine.editor.row_unpainted());
    mine.paint(true);
    assert!(!mine.editor.row_unpainted());
    assert!(mine.leaves(":q<CR>"));

    // Read before the row was painted, and given to the editor after.
    let (_rig, mut mine, _theirs) = saved_there("ahead");
    mine.go("oM<Esc>:w<CR>");
    mine.paint(false);
    assert!(!mine.leaves(":q<CR>"));

    // The line of a command hides the row.
    let (_rig, mut mine, _theirs) = saved_there("hidden");
    mine.go("oM<Esc>:w<CR>:");
    mine.paint(true);
    assert!(!mine.leaves("q<CR>"));
}

#[test]
fn a_quit_leaves_once_an_undo_has_shown_their_text() {
    let (rig, mut mine, _theirs) = saved_there("seen");
    assert!(mine.leaves("oM<Esc>:w<CR>u:wq<CR>"));
    assert_eq!(rig.disk("f"), PEER.as_bytes());
}

#[test]
fn some_lines_of_a_kept_edit_over_the_file_say_so_too() {
    let (rig, mut mine, _theirs) = saved_there("lines");
    mine.go("oM<Esc>:1,2w!<CR>");
    assert_eq!(mine.shows(), pair(MINE, OVER));
    assert_eq!(rig.disk("f"), b"one\nM\n");
    mine.go("u");
    assert_eq!(mine.editor.text(), PEER);
}

/// The window stays behind that edit, so the row offers no `u`.
#[test]
fn some_lines_over_an_edit_that_w12_told_of_say_so() {
    for saved in [false, true] {
        let (rig, mut mine, mut theirs) = both("told-lines", "ask");
        mine.go("oM<Esc>");
        theirs.go(":e!<CR>ggOPEER<Esc>");
        if saved {
            theirs.go(":w<CR>");
        }
        mine.go(":1,1w!<CR>");
        assert_eq!(mine.shows(), pair(MINE, W12), "{saved}");
        mine.go(":1,1w!<CR>");
        let over = "written over edits elsewhere";
        assert_eq!(mine.shows(), pair(MINE, over), "{saved}");
        assert_eq!(rig.disk("f"), b"one\n", "{saved}");
        mine.go("u");
        assert_eq!(mine.shows(), pair(MINE, W12), "{saved}");
    }
}

/// What the file had stays, so nothing is written over.
#[test]
fn lines_behind_the_own_file_go_over_no_edit_elsewhere() {
    let (rig, mut mine, mut theirs) = both("told-append", "ask");
    mine.go("oM<Esc>");
    theirs.go(":e!<CR>ggOPEER<Esc>:w<CR>");
    mine.go(":1w >><CR>");
    assert_eq!(mine.shows(), pair(MINE, W12));
    let had = rig.disk("f");
    mine.go(":1w >><CR>");
    assert_eq!(mine.shows(), pair(MINE, "appended"));
    assert_eq!(rig.disk("f"), [&had[..], b"one\n"].concat());

    let (rig, mut mine, _theirs) = saved_there("kept-append");
    mine.go("oM<Esc>:1w >><CR>");
    assert_eq!(mine.shows(), pair(MINE, "appended"));
    assert_eq!(rig.disk("f"), [PEER.as_bytes(), b"one\n"].concat());
    mine.go(":w<CR>");
    assert_eq!(mine.shows(), pair(MINE, OVER));
}

#[test]
fn a_window_that_follows_a_peer_without_rest_shows_the_end_of_it() {
    for lines in [1, 20_000] {
        let rig = Rig::new("upstream-restless");
        rig.file("f", TEXT.repeat(lines).as_bytes());
        let mut mine = Side::open(&rig);
        mine.go(":set upstream=follow<CR>l");
        let edits = restless(&rig, 0);
        Side::open(&rig).go("Onew<Esc>");
        edits.set(true);
        mine.rest();
        edits.set(false);
        mine.rest();
        let shared = mine.shared();
        assert!(shared.find("new") > Some(2), "the peer went on");
        assert_eq!(mine.editor.text(), shared, "{lines}");
        mine.go("Go;<Esc>:w<CR>");
        assert_eq!(rig.disk("f"), format!("{shared};\n").as_bytes());
    }
}

/// The pieces of the text shown are of several revisions, so nobody wrote
/// it. It goes to no file, and a reload brings one that somebody did.
#[test]
fn a_text_read_beside_a_peer_without_rest_is_not_written() {
    let rig = Rig::new("upstream-torn");
    let text = TEXT.repeat(20_000);
    rig.file("f", text.as_bytes());
    let edits = restless(&rig, 0);
    edits.set(true);
    let mut mine = Side::open(&rig);
    edits.set(false);
    let stale = "Cannot overwrite from a stale view";
    for (write, says) in [
        (":w copy<CR>", "W12"),
        (":1,2w copy<CR>", "W12"),
        (":1,2w!<CR>", "W12"),
        (":w! >> copy<CR>", "W12"),
        (":1,2w >><CR>", "W12"),
        (":w!<CR>", stale),
        ("x:w!<CR>", stale),
    ] {
        mine.go(write);
        let said = mine.editor.message();
        assert!(said.starts_with(says), "{write}: {said}");
        assert!(!rig.dir().join("copy").exists(), "{write}");
        assert_eq!(rig.disk("f"), text.as_bytes(), "{write}");
    }
    mine.go(":e!<CR>");
    assert_eq!(mine.editor.text(), mine.shared());
    mine.go(":w copy<CR>");
    assert_eq!(rig.disk("copy"), mine.shared().as_bytes());
}
