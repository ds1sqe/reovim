//! A forced quit or a reload goes back to the text a Client opened
//! on. That text can be another Client's unsaved edit: the history
//! keeps it while the Client has the Buffer open, so nobody loses it.

mod common;

use std::rc::Rc;

use common::{completed, one};
use reovim_client::Host;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::Rd;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, status};
use reovim_sdk::{decode, encode};
use reovim_text_api::history;

struct Person {
    host: Rc<Host>,
    editor: Rc<Editor>,
    tui: Tui,
}

impl Person {
    fn attached(rig: &Rig) -> Self {
        let host = rig.utilities();
        let editor = Editor::new();
        let table = one(editor.clone());
        let clip = rig.clipping();
        let mut tui = opened(&host, table, clip, "", Some("f"), None).unwrap();
        tui.frame(80, 24).unwrap();
        Self { host, editor, tui }
    }

    fn keys(&mut self, keys: &str) -> Step {
        let step = completed(&self.host, &mut self.tui, keys);
        self.tui.frame(80, 24).unwrap();
        step
    }
}

/// The ids the Server's history of `f` keeps, its head and published
/// revision, and the text it holds.
fn shared(rig: &Rig) -> (Vec<u64>, (u64, u64), String) {
    let mut client = rig.client();
    let list = client.resolve("/module/text").unwrap();
    let buffers = client.children(list).unwrap();
    let numbered = |rd: &Rd| {
        let name = client.name(*rd).unwrap();
        name.bytes().all(|byte| byte.is_ascii_digit())
    };
    let buffer = buffers.into_iter().find(numbered).unwrap();
    let tree = client.call_by_name(buffer, "tree", encode(&())).unwrap();
    let tree: history::Tree = decode(&tree).unwrap();
    let ids = tree.nodes.iter().map(|node| node.id).collect();
    let text = client.read_all(buffer).unwrap();
    (ids, (tree.head, tree.published), String::from_utf8(text).unwrap())
}

const OPENED: &str = "0123456789\n";
const EDITED: &str = "123456789\n";
/// Room for the opened text, the first edit of it and two more. A
/// further edit has to drop the oldest state that may go.
const LIMIT: usize = 40;

/// One person edits and leaves the edit unsaved in revision 2, then
/// another opens that text and edits on past the byte limit. The first
/// person stays attached when `both`; without, this is one person who
/// closed the terminal and attached again.
fn inherited(name: &str, both: bool) -> (Rig, Option<Person>, Person) {
    let rig = Rig::holding(name, LIMIT);
    rig.file("f", OPENED.as_bytes());
    let mut first = Person::attached(&rig);
    first.keys("x");
    let first = both.then_some(first);
    let mut person = Person::attached(&rig);
    assert_eq!(person.editor.text(), EDITED);
    person.keys("xxxx");
    let (ids, now, text) = shared(&rig);
    assert_eq!((&ids[..2], now), ([1, 2].as_slice(), (6, 1)), "3 made way");
    assert_eq!(text, "56789\n");
    (rig, first, person)
}

/// The first person takes the edit back, makes it again and saves it.
fn goes_on(rig: &Rig, mut first: Person) {
    for (keys, text) in [("u", OPENED), ("<C-r>", EDITED), (":w<CR>", EDITED)] {
        first.keys(keys);
        let said = status(&mut first.tui);
        assert_eq!(first.editor.text(), text, "{keys}: {said}");
        assert_eq!(shared(rig).2, text, "{keys}: {said}");
    }
    assert_eq!(rig.disk("f"), EDITED.as_bytes());
}

/// `keys` leave, and the Server holds what the person opened on.
fn leaves(keys: &str, setup: &str) {
    for both in [false, true] {
        let name = std::thread::current().name().unwrap().to_owned();
        let (rig, first, mut person) = inherited(&name, both);
        person.keys(setup);
        let step = person.keys(keys);
        let said = status(&mut person.tui);
        assert_eq!(step, Step::Quit(0), "{keys}, both {both}: {said}");
        let (_, now, text) = shared(&rig);
        assert_eq!((now, text.as_str()), ((2, 1), EDITED), "{keys}");
        assert_eq!(rig.disk("f"), OPENED.as_bytes());
        goes_on(&rig, first.unwrap_or_else(|| Person::attached(&rig)));
    }
}

#[test]
fn a_forced_quit_returns_to_the_unsaved_text_it_opened_on() {
    leaves(":q!<CR>", "");
}

#[test]
fn zq_returns_to_the_unsaved_text_it_opened_on() {
    leaves("ZQ", "");
}

#[test]
fn a_forced_quit_all_returns_to_the_unsaved_text_it_opened_on() {
    leaves(":qa!<CR>", "");
}

#[test]
fn a_forced_quit_after_an_undo_returns_to_the_text_it_opened_on() {
    leaves(":q!<CR>", "u");
}

#[test]
fn a_reload_returns_to_the_unsaved_text_it_opened_on() {
    for setup in ["", "u"] {
        for both in [false, true] {
            let (rig, first, mut person) = inherited("discard-e", both);
            person.keys(setup);
            person.keys(":e!<CR>");
            let said = status(&mut person.tui);
            assert_eq!(person.editor.text(), EDITED, "{setup}: {said}");
            assert_eq!(shared(&rig).1, (2, 1));
            // The same text is kept for the next time too.
            person.keys("xxxx:e!<CR>");
            assert_eq!(person.editor.text(), EDITED);
            assert_eq!(shared(&rig).1, (2, 1));
            assert_eq!(person.keys(":q!<CR>"), Step::Quit(0));
            goes_on(&rig, first.unwrap_or_else(|| Person::attached(&rig)));
        }
    }
}

/// A mounted view has a draft of its own, over the same Buffer: what
/// it opened on is kept for it as well.
#[test]
fn leaving_a_hex_view_returns_to_the_text_it_was_mounted_on() {
    for keys in [":e! other<CR>", ":bd! 0<CR>"] {
        for typed in ["", "x"] {
            let rig = Rig::holding("discard-hex", 52);
            rig.load("hex", reovim_module_hex::boot("")).unwrap();
            rig.file("f", OPENED.as_bytes());
            rig.file("other", b"");
            let mut first = Person::attached(&rig);
            first.keys("x");
            let mut person = Person::attached(&rig);
            person.keys(typed);
            let mounted = shared(&rig);
            person.keys(":mount hex<CR>10lr4lr1lr4lr4lr1lr4");
            let edited = shared(&rig);
            assert!(edited.1.0 >= mounted.1.0 + 5, "{edited:?}");
            assert!(edited.0.len() < 7, "some made way: {edited:?}");
            person.keys(keys);
            let said = status(&mut person.tui);
            let now = shared(&rig);
            assert_eq!((now.1, now.2), (mounted.1, mounted.2), "{keys} {said}");
        }
    }
}

/// Each of three people gets back what that person opened on.
#[test]
fn every_client_returns_to_the_state_it_opened_on() {
    let rig = Rig::holding("discard-three", 60);
    rig.file("f", OPENED.as_bytes());
    let mut first = Person::attached(&rig);
    first.keys("x");
    let mut second = Person::attached(&rig);
    second.keys("xx");
    let mut third = Person::attached(&rig);
    assert_eq!(third.editor.text(), "3456789\n");
    third.keys("xxxxxAbcdefgh<Esc>ibcdefgh<Esc>");
    let (ids, ..) = shared(&rig);
    assert!(ids.starts_with(&[1, 2, 4]) && !ids.contains(&5), "{ids:?}");
    assert_eq!(third.keys(":q!<CR>"), Step::Quit(0));
    assert_eq!(
        (shared(&rig).1, shared(&rig).2.as_str()),
        ((4, 1), "3456789\n")
    );
    assert_eq!(second.keys(":q!<CR>"), Step::Quit(0));
    assert_eq!((shared(&rig).1, shared(&rig).2.as_str()), ((2, 1), EDITED));
    goes_on(&rig, first);
}

/// A save ends it too: from there on a discard goes to the saved text.
#[test]
fn a_save_past_the_opening_text_releases_it() {
    let (rig, _first, mut person) = inherited("discard-saved", true);
    person.keys(":w<CR>xxAbcdefghijkl<Esc>");
    let (ids, now, _) = shared(&rig);
    assert_eq!((ids.contains(&2), now.1), (false, 6), "{ids:?}");
    assert_eq!(person.keys(":q!<CR>"), Step::Quit(0));
    let (_, now, text) = shared(&rig);
    assert_eq!((now, text.as_str()), ((6, 6), "56789\n"));
}

/// Another Client's unsaved text taken with `:e!`, without opening the
/// Buffer again, is what this one goes back to from then on.
#[test]
fn a_reload_that_takes_anothers_text_keeps_that_text() {
    let rig = Rig::holding("discard-taken", LIMIT);
    rig.file("f", OPENED.as_bytes());
    let mut person = Person::attached(&rig);
    let mut other = Person::attached(&rig);
    other.keys("x");
    person.keys("x:e!<CR>");
    assert_eq!(person.editor.text(), EDITED, "{}", status(&mut person.tui));
    person.keys("xxxx");
    let (ids, now, _) = shared(&rig);
    assert_eq!((&ids[..2], now), ([1, 2].as_slice(), (6, 1)));
    assert_eq!(person.keys(":q!<CR>"), Step::Quit(0));
    assert_eq!((shared(&rig).1, shared(&rig).2.as_str()), ((2, 1), EDITED));
}

/// What the person opened on before that reload has no holder then.
#[test]
fn a_reload_that_takes_anothers_text_releases_the_one_before() {
    let rig = Rig::holding("discard-retaken", LIMIT);
    rig.file("f", OPENED.as_bytes());
    let mut other = Person::attached(&rig);
    other.keys("x");
    let mut person = Person::attached(&rig);
    assert_eq!(person.editor.text(), EDITED);
    other.keys("x");
    person.keys("x:e!<CR>");
    let said = status(&mut person.tui);
    assert_eq!(person.editor.text(), "23456789\n", "{said}");
    person.keys("xxxx");
    let (ids, now, _) = shared(&rig);
    assert_eq!((&ids[..2], now), ([1, 3].as_slice(), (7, 1)), "{ids:?}");
}

#[test]
fn the_state_another_file_was_opened_on_keeps_none_of_this_one() {
    let rig = Rig::holding("discard-other-file", LIMIT);
    rig.file("f", OPENED.as_bytes());
    rig.file("other", b"abc\n");
    let mut person = Person::attached(&rig);
    let mut writer = Person::attached(&rig);
    writer.keys(":e other<CR>x");
    let mut reader = Person::attached(&rig);
    reader.keys(":e other<CR>");
    assert_eq!(reader.editor.text(), "bc\n");
    person.keys("xxxxx");
    let (ids, now, _) = shared(&rig);
    assert_eq!((now, ids.contains(&2)), ((6, 1), false), "{ids:?}");
}

/// Where only kept states fill the budget an edit is refused, and so is
/// a write, which would leave that edit out; a forced quit needs no room.
#[test]
fn kept_states_that_fill_the_budget_refuse_only_edits() {
    for (keys, end) in [(":w<CR>", (3, 1)), (":q!<CR>", (2, 1))] {
        let rig = Rig::holding("discard-full", 31);
        rig.file("f", OPENED.as_bytes());
        let mut first = Person::attached(&rig);
        first.keys("x");
        let mut person = Person::attached(&rig);
        person.keys("xx");
        let said = status(&mut person.tui);
        assert!(said.contains("history full"), "{said}");
        assert_eq!(shared(&rig).1, (3, 1));
        person.keys(keys);
        let said = status(&mut person.tui);
        assert_eq!(shared(&rig).1, end, "{keys}: {said}");
    }
}

/// `:e!` goes to the text the person opened on and not to the file: a
/// write over an outside change is refused as ever.
#[test]
fn a_reload_never_writes_over_an_outside_change() {
    let (rig, _first, mut person) = inherited("discard-outside", true);
    rig.file("f", b"new\n");
    person.keys(":e!<CR>:w<CR>");
    assert_eq!(person.editor.text(), EDITED);
    let said = status(&mut person.tui);
    assert!(said.contains("changed since reading it"), "{said}");
    assert_eq!(rig.disk("f"), b"new\n");
}

/// The next `:e!` in a row loads the file, and `u` still brings back
/// what the other person had not saved.
#[test]
fn a_reload_of_the_file_finds_room_in_a_full_history() {
    for file in [OPENED, "a longer text\n"] {
        let (rig, _first, mut person) = inherited("discard-load", true);
        rig.file("f", file.as_bytes());
        person.keys(":e!<CR>");
        assert_eq!(person.editor.text(), EDITED);
        for _ in 0..3 {
            person.keys(":e!<CR>");
            let said = status(&mut person.tui);
            assert_eq!(person.editor.text(), file, "{said}");
        }
        person.keys("u");
        assert_eq!(person.editor.text(), EDITED);
    }
}

/// One too large for all the room there is changes nothing.
#[test]
fn a_reload_that_no_drop_can_fit_keeps_text_and_history() {
    let (rig, _first, mut person) = inherited("discard-large", true);
    person.keys(":e!<CR>");
    let before = shared(&rig);
    rig.file("f", &[b'n'; LIMIT + 1]);
    for _ in 0..2 {
        person.keys(":e!<CR>");
        let said = status(&mut person.tui);
        assert!(said.contains("file too large or not enough space"), "{said}");
        assert_eq!(person.editor.text(), EDITED);
        assert_eq!(shared(&rig), before);
    }
}

/// Undo and redo take their target from the Server, so they walk the
/// states it kept.
#[test]
fn undo_and_redo_walk_only_the_states_the_server_kept() {
    for both in [false, true] {
        let (_rig, _first, mut person) = inherited("discard-walk", both);
        for text in ["456789\n", EDITED, OPENED, OPENED] {
            person.keys("u");
            let said = status(&mut person.tui);
            assert_eq!(person.editor.text(), text, "both {both}: {said}");
        }
        assert!(status(&mut person.tui).contains("Already at oldest change"));
        person.keys("<C-r><C-r><C-r>");
        assert_eq!(person.editor.text(), "56789\n", "both {both}");
    }
}

/// Closing the buffer is enough: its Client stays and works on.
#[test]
fn a_closed_buffer_releases_the_state_it_was_opened_on() {
    for keys in ["", ":e other<CR>:bd! 0<CR>"] {
        let rig = Rig::holding("discard-closed", LIMIT);
        rig.file("f", OPENED.as_bytes());
        rig.file("other", b"");
        let mut first = Person::attached(&rig);
        first.keys("x");
        let mut person = Person::attached(&rig);
        person.keys(keys);
        first.keys("xxxx");
        let (ids, ..) = shared(&rig);
        assert_eq!(ids.contains(&2), keys.is_empty(), "{keys}: {ids:?}");
    }
}

/// A save releases the opening text, and a later save of the very
/// first one makes the draft ask for it again. It is gone: the person
/// gets the saved text and is told so.
#[test]
fn a_reload_whose_text_is_gone_shows_the_saved_text_and_says_so() {
    let rig = Rig::holding("discard-gone", 40);
    rig.file("f", b"");
    let mut first = Person::attached(&rig);
    first.keys("i0123456789<Esc>");
    let mut person = Person::attached(&rig);
    let notices = reovim_plugin_notifications::boot();
    let (module, drivers) = (notices.module, notices.drivers);
    person.host.load("notifications", module, drivers).unwrap();
    person.keys("x:w<CR>xxx");
    let (ids, now, _) = shared(&rig);
    assert_eq!((ids.contains(&1), ids.contains(&2)), (true, false), "{now:?}");
    person.keys("uuuuuuuu:w<CR>");
    assert_eq!(shared(&rig).1, (1, 1));
    person.keys("ihello<Esc>:e!<CR>");
    while person.tui.tick().unwrap() != Step::Same {
        person.tui.frame(80, 24).unwrap();
    }
    let said = status(&mut person.tui);
    assert_eq!(shared(&rig).1, (1, 1), "{said}");
    assert!(said.contains("is gone: back to the saved text"), "{said}");
}
