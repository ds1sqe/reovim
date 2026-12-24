//! Text the Server has no room for stays on the screen, unsaved, and
//! nothing writes or leaves without it.

mod common;

use std::rc::Rc;

use common::{completed, one};
use reovim_client::{Client, Host};
use reovim_client_api::draft;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, status};
use reovim_sdk::{cell, ops, walk::ROOT};
use reovim_text_api::{history, text};

const TEXT: &str = "one two\nthree four\n";
const FULL: &str = "E: history full: change kept here, not stored";
const NOT_WRITTEN: &str = "E: not written: history full";

struct Person {
    rig: Rig,
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Person {
    /// One file open in a Server with room for `room` bytes of history.
    fn with(room: usize) -> Self {
        Self::over(room, TEXT.as_bytes())
    }

    fn over(room: usize, text: &[u8]) -> Self {
        let name = std::thread::current().name().unwrap().replace("::", "-");
        let rig = Rig::holding(&name, room);
        rig.load("hex", reovim_module_hex::boot("")).unwrap();
        rig.file("f", text);
        rig.file("small", b"");
        let host = rig.utilities();
        let editor = Editor::new();
        let table = one(editor.clone());
        let clip = rig.clipping();
        let mut tui = opened(&host, table, clip, "", Some("f"), None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { rig, host, editor, tui }
    }

    fn full() -> Self {
        Self::with(TEXT.len())
    }

    fn keys(&mut self, keys: &str) -> Step {
        let step = completed(&self.host, &mut self.tui, keys);
        self.tui.frame(80, 24).unwrap();
        step
    }

    fn said(&mut self) -> String {
        status(&mut self.tui)
    }

    /// All of `keys` before the editor has run the first.
    fn at_once(&mut self, keys: &str) {
        let own = self.host.own();
        let path = "/self/dev/input/keyboard";
        let keyboard = cell::resolve(&own, ROOT, path).unwrap();
        let keys = reovim_plugin_vim::notation::keys(keys).unwrap();
        let codes = keys.iter().flat_map(|key| key.code().to_le_bytes());
        ops::put(&own, keyboard, codes.collect()).unwrap();
        for _ in 0..4 {
            assert_ne!(self.tui.tick().unwrap(), Step::Quit(0));
        }
        self.tui.frame(80, 24).unwrap();
    }

    fn pending(&self) -> String {
        let own = self.host.own();
        let rd = cell::resolve(&own, ROOT, "/self/vim/pending").unwrap();
        let word = String::from_utf8(ops::bytes(&own, rd).unwrap()).unwrap();
        word.trim_start().replace('\n', "; ")
    }

    /// Another Client with the same Buffer open.
    fn other(&self, rights: Rights) -> (Client, Handle) {
        let mut other = self.rig.client();
        let list = other.resolve("/module/text").unwrap();
        let buffers = other.children(list).unwrap();
        let numbered = |rd: &Rd| {
            let name = other.name(*rd).unwrap();
            name.bytes().all(|byte| byte.is_ascii_digit())
        };
        let buffer = buffers.into_iter().find(numbered).unwrap();
        let h = other.open(buffer, rights).unwrap();
        (other, h)
    }

    fn unchanged(&self) {
        assert_eq!(self.rig.disk("f"), TEXT.as_bytes());
    }
}

/// Every way to change text, and what it leaves on the screen.
#[test]
fn a_refused_change_stays_whatever_made_it() {
    let long = "q".repeat(600);
    let typed = format!("i{long}<Esc>");
    let rows = [
        ("ihello<Esc>", format!("hello{TEXT}")),
        (&typed, format!("{long}{TEXT}")),
        ("x", "ne two\nthree four\n".into()),
        ("dd", "three four\n".into()),
        ("cwnew<Esc>", "new two\nthree four\n".into()),
        (":%s/o/0/g<CR>", "0ne tw0\nthree f0ur\n".into()),
        ("yyp", format!("one two\n{TEXT}")),
        ("qaxqu@a", "ne two\nthree four\n".into()),
        ("<C-v>jIz<Esc>", "zone two\nzthree four\n".into()),
        ("Rabc<Esc>", "abc two\nthree four\n".into()),
        ("ofive<Esc>", "one two\nfive\nthree four\n".into()),
        ("xihello<Esc>", "hellone two\nthree four\n".into()),
        ("xxjx.", "e two\nree four\n".into()),
    ];
    for (keys, after) in &rows {
        let mut person = Person::full();
        person.keys(keys);
        assert_eq!(&person.editor.text(), after, "{keys:.20}");
        assert!(person.said().contains(FULL), "{keys:.20}: {}", person.said());
        assert_eq!(person.keys(":w<CR>"), Step::Changed, "{keys:.20}");
        assert_eq!(&person.editor.text(), after, "{keys:.20}");
        assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
        person.unchanged();
    }
}

#[test]
fn nothing_writes_or_leaves_with_refused_text() {
    let why = "E37: No write since last change: history full";
    for (keys, word) in [
        (":w<CR>", NOT_WRITTEN),
        (":w!<CR>", NOT_WRITTEN),
        (":wq<CR>", NOT_WRITTEN),
        (":x<CR>", NOT_WRITTEN),
        ("ZZ", NOT_WRITTEN),
        (":wa<CR>", NOT_WRITTEN),
        (":wqa<CR>", NOT_WRITTEN),
        (":q<CR>", why),
        (":qa<CR>", why),
    ] {
        refused_twice("ihello<Esc>", keys, word);
        refused_twice(&format!("i{}<Esc>", "q".repeat(300)), keys, word);
    }
}

/// The text is there, so the keys behind it run. Those behind the write
/// that is refused were typed for a file that has it: they do not.
#[test]
fn keys_behind_a_write_without_room_are_dropped_until_esc() {
    let waits = "Refused, keys are dropped until Esc; not written: \"f\"";
    for write in [":w<CR>", ":wq<CR>", ":x<CR>", "ZZ", ":wa<CR>"] {
        let mut person = Person::full();
        person.keys("ihello<Esc>");
        person.at_once(&format!("x{write}dd:q!<CR>"));
        let kept = format!("hell{TEXT}");
        assert_eq!(person.editor.text(), kept, "{write}");
        assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
        assert_eq!(person.pending(), waits, "{write}");
        person.keys("<Esc>x");
        assert_eq!(
            person.editor.text(),
            format!("hell{}", &TEXT[1..]),
            "{write}"
        );
        person.unchanged();
    }
}

/// From another file the row names the file and says why, on the way to
/// that file as well, and in a second window.
#[test]
fn another_files_refused_text_is_named() {
    let unsaved =
        "E162: No write since last change for buffer \"f\": history full";
    let unwritten = "E: \"f\" not written: history full";
    for before in ["", ":split<CR>"] {
        for (keys, word) in [
            (":wa<CR>", unwritten),
            (":wa!<CR>", unwritten),
            (":wqa<CR>", unwritten),
            (":qa<CR>", unsaved),
        ] {
            let mut person = Person::full();
            person.keys(&format!("ihello<Esc>{before}:e small<CR>"));
            assert_eq!(person.editor.text(), "", "{}", person.said());
            assert_eq!(person.keys(keys), Step::Changed, "{keys}");
            let said = person.said();
            assert!(said.contains(word), "{before}{keys}: {said}");
            person.keys("j");
            let said = person.said();
            assert!(!said.contains(FULL), "{before}{keys}: {said}");
            person.unchanged();
        }
    }
    // Of two such files the one it goes to.
    let mut person = Person::full();
    person.rig.file("third", b"");
    person.keys("ihello<Esc>:e small<CR>ihello<Esc>");
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys(":e third<CR>:qa<CR>");
    assert!(person.said().contains(unsaved), "{}", person.said());
    // Arriving by name says that the text is not stored.
    let mut person = Person::full();
    person.keys("ihello<Esc>:e small<CR>:e f<CR>");
    assert!(person.said().contains(FULL), "{}", person.said());
}

/// `keys` in one burst with the typing, and again after it.
fn refused_twice(typing: &str, keys: &str, word: &str) {
    let mut person = Person::full();
    for keys in [format!("{typing}{keys}"), keys.to_owned()] {
        assert_eq!(person.keys(&keys), Step::Changed, "{keys:.9}");
        let said = person.said();
        assert!(said.contains(word), "{keys:.9} {word}: {said}");
        assert!(person.editor.text().ends_with(TEXT));
        assert_ne!(person.editor.text(), TEXT);
        person.unchanged();
    }
}

#[test]
fn a_person_can_drop_refused_text_or_copy_it() {
    for (keys, step) in
        [(":q!<CR>", Step::Quit(0)), (":qa!<CR>", Step::Quit(0))]
    {
        let mut person = Person::full();
        assert_eq!(person.keys(&format!("ihello<Esc>{keys}")), step);
        person.unchanged();
    }
    let mut person = Person::full();
    person.keys("ihello<Esc>:w copy<CR>");
    let kept = format!("hello{TEXT}");
    assert_eq!(person.rig.disk("copy"), kept.as_bytes(), "{}", person.said());
    assert_eq!(person.editor.text(), kept);
    person.keys(":e!<CR>");
    assert_eq!(person.editor.text(), TEXT, "{}", person.said());
    person.keys(":w<CR>");
    assert!(!person.said().contains(NOT_WRITTEN), "{}", person.said());
    assert_eq!(person.keys(":q<CR>"), Step::Quit(0));
}

/// Once the refused text is dropped the file has no change to discard, so
/// its load needs no room.
#[test]
fn a_forced_load_needs_no_room_after_refused_text() {
    let mut person = Person::full();
    person.keys("ihello<Esc>:e!<CR>");
    assert_eq!(person.editor.text(), TEXT);
    assert!(!person.said().contains("space"), "{}", person.said());
}

/// A large file is read by pages; the place of an edit counts from the
/// first byte of the file.
#[test]
fn a_refused_byte_far_in_a_large_file_keeps_its_place() {
    let mut person = Person::over(262_900, &vec![0; 100_000_000]);
    person.keys(":mount hex<CR>3125001G10lrA10lrBu");
    assert!(person.said().contains(FULL), "{}", person.said());
    let ctx = person.host.own();
    let h = ctx.open(person.tui.over().unwrap(), Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let edits = draft::Call(&mut calls, h).source_edits().unwrap().edits;
    ops::close(&ctx, h).unwrap();
    let edits: Vec<_> = edits.into_iter().map(|e| (e.at, e.bytes)).collect();
    assert_eq!(edits, [(50_000_000, vec![0xa0])]);
}

#[test]
fn undo_takes_refused_changes_back_one_at_a_time() {
    let mut person = Person::full();
    person.keys("xAend<Esc>jdd");
    let states = [
        "ne twoend\n",
        "ne twoend\nthree four\n",
        "ne two\nthree four\n",
        TEXT,
    ];
    assert_eq!(person.editor.text(), states[0]);
    for state in &states[1..] {
        person.keys("u");
        assert_eq!(person.editor.text(), *state);
    }
    person.keys("u");
    assert_eq!(person.editor.text(), TEXT);
    assert!(person.said().contains("oldest"), "{}", person.said());
    for state in states[..3].iter().rev() {
        person.keys("<C-r>");
        assert_eq!(person.editor.text(), *state);
    }
    // All taken back, there is nothing to save.
    person.keys("uuu");
    assert_eq!(person.keys(":q<CR>"), Step::Quit(0));
}

/// The row says nothing more once the last refused change is taken back.
#[test]
fn the_row_is_clear_when_nothing_is_refused_any_more() {
    let mut person = Person::with(45);
    person.keys("xihello<Esc>");
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys("u");
    assert_eq!(person.editor.message(), "");
    person.keys("<C-r>:w<CR>");
    assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
    person.keys("u");
    assert_eq!(person.editor.message(), "");
}

/// Refused changes stand on stored ones: `u` goes on into those, and
/// `Ctrl-r` brings all of them back in their order.
#[test]
fn redo_brings_back_stored_and_then_refused_changes() {
    let mut person = Person::with(45);
    person.keys("x");
    assert!(!person.said().contains(FULL), "{}", person.said());
    let mut states = vec![TEXT.to_owned(), person.editor.text()];
    for keys in ["ihello<Esc>", "jAworld<Esc>"] {
        person.keys(keys);
        assert!(person.said().contains(FULL), "{}", person.said());
        states.push(person.editor.text());
    }
    for _ in 0..2 {
        for state in states[..3].iter().rev() {
            person.keys("u");
            assert_eq!(person.editor.text(), *state, "{}", person.said());
        }
        assert_eq!(person.editor.message(), "");
        for state in &states[1..] {
            person.keys("<C-r>");
            assert_eq!(person.editor.text(), *state, "{}", person.said());
        }
    }
}

/// What a new change ends does not come back, this person's or another
/// Client's, stored or refused.
#[test]
fn a_new_change_ends_the_way_on() {
    // Refused, below the stored change and on it.
    let long = "q".repeat(40);
    for (keys, over) in [("uuu", TEXT), ("uu", &TEXT[1..])] {
        let mut person = Person::with(58);
        person.keys("xihello<Esc>jAworld<Esc>");
        assert!(person.said().contains(FULL), "{}", person.said());
        person.keys(&format!("{keys}i{long}<Esc>"));
        let again = format!("{long}{over}");
        assert_eq!(person.editor.text(), again, "{keys}");
        assert!(person.said().contains(FULL), "{}", person.said());
        for (back, state) in [("u", over), ("<C-r>", &again), ("<C-r>", &again)]
        {
            person.keys(back);
            assert_eq!(person.editor.text(), state, "{keys}{back}");
        }
        assert!(person.said().contains("newest"), "{}", person.said());
    }
    // Stored, though the text is the one before it again.
    let mut person = Person::with(200);
    person.keys(&format!("i{}<Esc>u", "q".repeat(200)));
    assert_eq!(person.editor.text(), TEXT);
    person.keys("iz<Esc>x<C-r>");
    assert_eq!(person.editor.text(), TEXT, "{}", person.said());
    // Another Client's, and all of it undone again.
    let mut person = Person::with(200);
    person.keys(&format!("x:w<CR>i{}<Esc>", "q".repeat(200)));
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys("u");
    let (mut other, h) = person.other(Rights::WRITE);
    let edit = text::Edit { at: 0, len: 1, text: String::new() };
    text::Call(other.tree(), h).replace(edit).unwrap();
    person.keys(":checktime<CR>");
    assert_eq!(person.editor.text(), TEXT[2..], "{}", person.said());
    for (keys, state) in [
        ("<C-r>", &TEXT[2..]),
        ("u", &TEXT[1..]),
        ("<C-r>", &TEXT[2..]),
        ("<C-r>", &TEXT[2..]),
    ] {
        person.keys(keys);
        assert_eq!(person.editor.text(), state, "{keys}: {}", person.said());
    }
}

/// `u`, `Ctrl-r` and new changes in any order leave the text and the
/// cursor that they leave where there is room.
#[test]
fn undo_and_redo_go_as_with_room() {
    let long = "q".repeat(40);
    let typed = [format!("i{long}<Esc>"), format!("jA{long}<Esc>")];
    let keys =
        ["u", "<C-r>", "u", "<C-r>", "gg", "G$", "guu", &typed[0], &typed[1]];
    for seed in 1_u32..=8 {
        let (mut full, mut room) = (Person::with(48), Person::with(1 << 20));
        full.keys("x");
        room.keys("x");
        let (mut random, mut trace) = (seed, String::new());
        let mut refused = 0;
        for _ in 0..60 {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let key = keys[(random >> 16) as usize % keys.len()];
            trace.push_str(&key[..key.len().min(5)]);
            full.keys(key);
            room.keys(key);
            let shown = |it: &Person| (it.editor.text(), it.editor.position());
            let (ours, theirs) = (shown(&full), shown(&room));
            assert_eq!(ours, theirs, "{seed} {trace}: {}", full.said());
            refused += usize::from(full.said().contains("history full"));
        }
        assert!(refused > 3, "{seed} {trace}");
    }
}

/// A command that found nothing to change is a step of its own, and its
/// turn is where it was typed among the refused changes.
#[test]
fn a_step_without_a_change_waits_for_the_refused_ones_after_it() {
    let text = "one two\n  three four\nfive\nsix seven\neight\n";
    for (keys, steps) in [
        ("pD", &["u", "u"][..]),
        ("guu~", &["u", "u", "<C-r>", "<C-r>"]),
        ("DguuG~", &["u", "u", "u", "<C-r>", "<C-r>", "<C-r>"]),
        ("guuD~dd", &["u", "u", "u", "u", "<C-r>", "<C-r>", "<C-r>", "<C-r>"]),
    ] {
        let [mut full, mut room] =
            [60, 1 << 20].map(|room| Person::over(room, text.as_bytes()));
        full.keys(keys);
        room.keys(keys);
        assert!(full.said().contains(FULL), "{keys}: {}", full.said());
        for (at, step) in steps.iter().enumerate() {
            full.keys(step);
            room.keys(step);
            let shown = |it: &Person| (it.editor.text(), it.editor.position());
            assert_eq!(shown(&full), shown(&room), "{keys} {step} {at}");
        }
    }
}

/// The next change asks again, and what fits by then is stored.
#[test]
fn refused_text_is_sent_once_there_is_room() {
    let mut person = Person::with(TEXT.len() * 2 + 30);
    person.keys(&format!("i{}<Esc>", "q".repeat(300)));
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys("290X:w<CR>");
    let kept = format!("{}{TEXT}", "q".repeat(10));
    assert_eq!(person.editor.text(), kept, "{}", person.said());
    assert_eq!(person.rig.disk("f"), kept.as_bytes(), "{}", person.said());
    assert_eq!(person.keys(":q<CR>"), Step::Quit(0));
}

/// The Server has refused changes as one state, which `u` takes back to
/// the place of the first. Those that `:e!` drops leave no place.
#[test]
fn refused_changes_leave_the_place_of_what_was_stored() {
    let text = "a\nb\nc\nd\ne\n";
    let long = "q".repeat(300);
    let mut person = Person::over(text.len() * 2 + 30, text.as_bytes());
    person.keys(&format!("4GA{long}<Esc>"));
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys("gg:4s/q\\+/y/<CR>:w<CR>");
    assert_eq!(person.rig.disk("f"), b"a\nb\nc\ndy\ne\n", "{}", person.said());
    person.keys("gg:4s/$/z/<CR>2Gu");
    assert_eq!(person.editor.position(), (0, 0));
    person.keys("2Gu");
    assert_eq!(person.editor.text(), text, "{}", person.said());
    assert_eq!(person.editor.position(), (3, 0));

    let mut person = Person::over(text.len() * 2 + 30, text.as_bytes());
    person.keys(&format!("2Gx4GA{long}<Esc>"));
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys(":e!<CR>5Gx");
    assert_eq!(person.editor.text(), text.replace('e', ""));
    person.keys("ggu");
    assert_eq!(person.editor.position(), (4, 0));
}

/// A write asks again: another Client held an old state open, and the
/// Server may let it go once that Client has closed it.
#[test]
fn a_write_asks_again_for_room() {
    let mut person = Person::with(60);
    person.keys("x");
    let (mut other, h) = person.other(Rights::WRITE | Rights::LINK);
    person.keys("xx");
    assert!(person.said().contains(FULL), "{}", person.said());
    person.keys(":w<CR>");
    assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
    other.close(h).unwrap();
    person.keys(":w<CR>");
    let kept = person.editor.text();
    assert_eq!(kept, " two\nthree four\n");
    assert_eq!(person.rig.disk("f"), kept.as_bytes(), "{}", person.said());
    assert_eq!(person.keys(":q<CR>"), Step::Quit(0));
}

/// A write stores what is there; what was taken back before it still
/// comes back after it.
#[test]
fn a_change_taken_back_outlives_a_write() {
    let mut person = Person::with(60);
    person.keys("x");
    let (mut other, h) = person.other(Rights::WRITE | Rights::LINK);
    person.keys("xxxu");
    let text = person.editor.text();
    assert_eq!(text, TEXT[3..], "{}", person.said());
    assert!(person.said().contains(FULL), "{}", person.said());
    other.close(h).unwrap();
    person.keys(":w<CR>");
    assert_eq!(person.rig.disk("f"), text.as_bytes(), "{}", person.said());
    person.keys("<C-r>");
    assert_eq!(person.editor.text(), TEXT[4..], "{}", person.said());
}

/// A file without a last newline gets it on a write that has room; a
/// refused write adds nothing that `u` would have to take back first.
#[test]
fn a_refused_write_adds_no_newline() {
    let mut person = Person::over(3, b"abc");
    person.keys("x:w<CR>");
    assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
    person.keys("iq<Esc>:w<CR>:wq<CR>ZZ");
    assert_eq!(person.editor.text(), "qbc");
    assert!(person.said().contains(NOT_WRITTEN), "{}", person.said());
    person.keys("u");
    assert_eq!(person.editor.text(), "bc");
    person.keys("u");
    assert_eq!(person.editor.text(), "abc");
}

/// A look at the file again is no change by another Client.
#[test]
fn refused_text_is_not_taken_for_another_clients_change() {
    let mut person = Person::full();
    person.keys("ihello<Esc>");
    for keys in [":split<CR>", ":checktime<CR>", ":e small<CR>:e f<CR>"] {
        person.keys(keys);
        let said = person.said();
        assert!(!said.contains("W12"), "{keys}: {said}");
        assert_eq!(
            person.editor.text(),
            format!("hello{TEXT}"),
            "{keys}: {said}"
        );
    }
}

/// The Hex view edits the same Buffer, and reads it from the Server.
#[test]
fn the_hex_view_keeps_refused_bytes_and_waits_for_refused_text() {
    let mut person = Person::full();
    person.keys(":mount hex<CR>");
    let before = person.editor.text();
    assert!(before.starts_with("00000000: 6f6e"), "{before}");
    person.keys("10lr7");
    assert!(person.editor.text().starts_with("00000000: 7f6e"));
    assert!(person.said().contains(FULL), "{}", person.said());
    // What the view cannot be is taken back alone.
    person.keys("0rz");
    assert!(person.editor.text().starts_with("00000000: 7f6e"));
    for (keys, word) in
        [(":w<CR>", NOT_WRITTEN), (":wq<CR>", NOT_WRITTEN), (":q<CR>", "E37")]
    {
        assert_eq!(person.keys(keys), Step::Changed);
        assert!(person.said().contains(word), "{keys}: {}", person.said());
    }
    person.keys(":umount<CR>");
    assert!(person.editor.text().starts_with("00000000: 7f6e"));
    assert!(person.said().contains("history full"), "{}", person.said());
    person.keys("u");
    assert_eq!(person.editor.text(), before);
    person.keys(":umount<CR>ihello<Esc>:mount hex<CR>");
    assert_eq!(person.editor.text(), format!("hello{TEXT}"));
    assert!(person.said().contains("history full"), "{}", person.said());
    person.unchanged();
}

/// `:w NAME` in a Hex view writes what is on the screen, the changes of
/// both lanes in their order, and no other Client is made up.
#[test]
fn the_hex_view_copies_refused_bytes() {
    let rest = &TEXT[2..];
    let on = |first: &[u8]| [first, rest.as_bytes()].concat();
    // The digits start in column 10, the characters in column 51.
    for (keys, first) in [
        ("10lr7", *b"\x7fn"),
        ("13lr1", *b"oa"),
        ("10lr7051lrZ", *b"Zn"),
        ("51lrZ010lr7", *b"zn"),
    ] {
        let mut person = Person::full();
        person.keys(&format!(":mount hex<CR>{keys}"));
        assert!(person.said().contains(FULL), "{keys}: {}", person.said());
        for write in [":w copy<CR>", ":w! copy<CR>"] {
            person.keys(write);
            let said = person.said();
            assert!(said.contains("written"), "{keys}{write}: {said}");
            assert_eq!(person.rig.disk("copy"), on(&first), "{keys}{write}");
        }
        person.unchanged();
    }
    // A change by another one is, here the undo of what was stored.
    let mut person = Person::with(45);
    person.keys("x:mount hex<CR>10lr7");
    assert!(person.said().contains(FULL), "{}", person.said());
    let (mut other, h) = person.other(Rights::WRITE);
    history::Call(other.tree(), h).undo().unwrap();
    person.keys(":w copy<CR>");
    assert!(person.said().contains("W12"), "{}", person.said());
    assert!(!person.rig.dir().join("copy").exists());
}

/// An edit no byte can be, made and put right before the Server sees it,
/// takes no refused change along and does not spoil the next ones.
#[test]
fn an_impossible_edit_put_right_costs_nothing() {
    let mut person = Person::full();
    person.keys(":mount hex<CR>10lr7");
    let refused = person.editor.text();
    assert!(refused.starts_with("00000000: 7f6e"), "{refused}");
    let list = person.host.own();
    let mut ctx: &dyn Calls = &list;
    let drafts = cell::resolve(ctx, ROOT, "/self/dev/buffers").unwrap();
    let drafts = ops::children(ctx, drafts).unwrap();
    let shown =
        |rd: &Rd| ops::bytes(ctx, *rd).is_ok_and(|b| b == refused.as_bytes());
    let draft = drafts.into_iter().find(shown).unwrap();
    let h = ctx.open(draft, Rights::READ | Rights::WRITE).unwrap();
    for digit in ["z", "f"] {
        let edit = text::Edit { at: 11, len: 1, text: digit.into() };
        text::Call(&mut ctx, h).replace(edit).unwrap();
    }
    let mut call = draft::Call(&mut ctx, h);
    assert_eq!(call.sync(), Err(Error::NoSpace));
    ops::close(ctx, h).unwrap();
    assert_eq!(person.editor.text(), refused);
    person.keys("012lr1");
    let text = person.editor.text();
    assert!(text.starts_with("00000000: 7f1e"), "{text}: {}", person.said());
}

/// What replays keys runs all of them behind a kept edit, as it does
/// with room: the Esc too, so `:w` is a command and not text.
#[test]
fn keys_that_are_replayed_all_run() {
    for keys in [
        "qaiMAC<Esc>q@a",
        "qaiMAC<Esc>q2@a",
        "qaiMAC<Esc>q@a@@",
        "iMAC<Esc>.",
        "iMAC<Esc>2.",
        "qaiMAC<M-q>@a",
        ":s/o/MAC/<CR>@:",
    ] {
        let mut room = Person::with(1 << 20);
        room.keys(keys);
        let mut full = Person::full();
        full.keys(keys);
        let text = room.editor.text();
        assert_ne!(text, TEXT, "{keys}");
        assert_eq!(full.editor.text(), text, "{keys}");
        full.keys(":w<CR>");
        assert_eq!(full.editor.text(), text, "{keys}");
        assert!(full.said().contains(NOT_WRITTEN), "{keys}: {}", full.said());
    }
}

/// A put larger than one message carries stays like any other change.
#[test]
fn a_put_of_more_than_one_message_stays() {
    let line = "z".repeat(30_000);
    let text = format!("{line}\n");
    for refused in ["", "ihello<Esc>"] {
        let mut person = Person::over(text.len(), text.as_bytes());
        person.keys(&format!("y${refused}"));
        let before = person.editor.text();
        person.keys("40p");
        assert!(person.said().contains(FULL), "{}", person.said());
        let length = before.len() + 40 * line.len();
        assert_eq!(person.editor.text().len(), length, "{refused}");
        person.keys("u");
        assert!(person.editor.text() == before, "{refused}");
    }
}

/// Bytes that are no text are changed in a Hex view, and kept there.
#[test]
fn a_refused_byte_beside_others_that_are_no_text_stays() {
    let bytes = b"one\xff two\n";
    let mut person = Person::over(bytes.len(), bytes);
    person.keys(":mount hex<CR>10lr7");
    let kept = person.editor.text();
    assert!(kept.starts_with("00000000: 7f6e 65ff"), "{kept}");
    for keys in [":w<CR>", ":wq<CR>", "ZZ", ":q<CR>"] {
        assert_eq!(person.keys(keys), Step::Changed);
        assert_eq!(person.editor.text(), kept, "{keys}");
        assert!(person.said().contains("history full"), "{}", person.said());
    }
    assert_eq!(person.rig.disk("f"), bytes);
    person.keys("u");
    assert!(person.editor.text().starts_with("00000000: 6f6e"));
}

/// Another Client's change in front of this one's: the text stays, and
/// neither a write nor a quit goes past it without a word.
#[test]
fn text_behind_another_clients_change_stays() {
    for keys in [":w<CR>", ":wq<CR>", "ZZ", ":wa<CR>", ":q<CR>"] {
        let mut person = Person::with(1_000);
        let (mut other, h) = person.other(Rights::WRITE);
        let edit = text::Edit { at: 0, len: 1, text: "O".into() };
        text::Call(other.tree(), h).replace(edit).unwrap();
        person.keys("ihello<Esc>");
        assert_eq!(person.editor.text(), format!("hello{TEXT}"));
        assert_eq!(person.keys(keys), Step::Changed, "{keys}");
        assert_eq!(person.editor.text(), format!("hello{TEXT}"), "{keys}");
        assert_ne!(person.said(), "", "{keys}");
        person.unchanged();
    }
}

/// A forced quit drops what the Server refused and what it took.
#[test]
fn a_forced_quit_drops_stored_and_refused_changes() {
    for (keys, quit) in [
        ("xx", ":q!<CR>"),
        ("xx", ":qa!<CR>"),
        (":mount hex<CR>10lr7lr1", ":q!<CR>"),
        (":mount hex<CR>10lr7lr1", ":qa!<CR>"),
    ] {
        let mut person = Person::with(45);
        person.keys(keys);
        assert!(person.said().contains(FULL), "{keys}: {}", person.said());
        let (mut other, h) = person.other(Rights::READ);
        assert_eq!(person.keys(quit), Step::Quit(0), "{keys}{quit}");
        let info = other.read(h, 0, 100).unwrap();
        assert_eq!(info, TEXT.as_bytes(), "{keys}{quit}");
        person.unchanged();
    }
}

/// Escape refuses a block insert as too large, and an arrow key had made
/// two changes of it: both go, stored or not, and none is left for `u`.
#[test]
fn a_block_insert_too_large_goes_whole_without_room() {
    let old = format!("ab o {}\n", "x".repeat(9_594)).repeat(1_900);
    for (room, stored) in [(old.len(), 0), (2 * old.len() + 10_000, 1)] {
        let mut person = Person::over(room, old.as_bytes());
        person.keys("<C-v>GIQQ<Left>Q<Esc>");
        assert_eq!(person.editor.message(), "E: the change is over 15 MiB");
        assert!(person.editor.text() == old, "{stored} stored");
        person.keys("u");
        assert!(person.editor.text() == old, "{stored} stored: `u`");
    }
}

/// Another Client takes back the stored change under a refused one. The
/// text stays until one `:e!`, which loads the file.
#[test]
fn a_refused_change_over_one_that_is_taken_back_stays_until_dropped() {
    for keys in [":w<CR>", ":wq<CR>", "ZZ", ":wa<CR>", ":q<CR>", "l"] {
        let mut person = Person::with(45);
        person.keys("xx");
        assert!(person.said().contains(FULL), "{keys}: {}", person.said());
        let (mut other, h) = person.other(Rights::WRITE);
        history::Call(other.tree(), h).undo().unwrap();
        assert_eq!(person.keys(keys), Step::Changed, "{keys}");
        assert_eq!(person.editor.text(), &TEXT[2..], "{keys}");
        person.unchanged();
        assert_eq!(person.keys(":q<CR>"), Step::Changed, "{keys}");
        assert!(person.said().contains("E37"), "{keys}: {}", person.said());
        person.keys(":e!<CR>");
        assert_eq!(person.editor.text(), TEXT, "{keys}: {}", person.said());
        assert_eq!(person.keys(":q<CR>"), Step::Quit(0), "{keys}");
    }
}
