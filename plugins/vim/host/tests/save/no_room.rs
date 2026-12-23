//! An edit that has no room is refused. The keys behind it were typed for
//! a text that is not there: a save would say that it was written, and a
//! quit would lose it.

use super::stop::word;
use super::{Editor, Rc, Rig, common, lines, said, typed};
use reovim_client::Host;
use reovim_client_api::Key;
use reovim_client_tui::{Step, Tui};
use reovim_plugin_vim::notation;
use reovim_rig::opened;
use reovim_sdk::{cell, ops, walk::ROOT};

/// `a` on the screen, whose four bytes are all that the Buffers hold.
fn full(name: &str) -> (Rig, Rc<Host>, Tui, Rc<Editor>) {
    holding(name, "abc\n", 4)
}

/// `a` on the screen, and Buffers that hold `bytes` in all.
pub fn holding(
    name: &str,
    text: &str,
    bytes: usize,
) -> (Rig, Rc<Host>, Tui, Rc<Editor>) {
    let rig = Rig::holding(name, bytes);
    rig.file("a", text.as_bytes());
    let (host, editor) = (rig.utilities(), Editor::new());
    let table = common::one(editor.clone());
    let clip = rig.clipping();
    let mut tui = opened(&host, table, clip, "", Some("a"), None).unwrap();
    // As in the app, a script resolves the keys of an Insert.
    editor.prepare(&host.own());
    tui.frame(80, 24).unwrap();
    (rig, host, tui, editor)
}

/// The terminal still holds the save, and is told to drop it.
#[test]
fn an_edit_with_no_room_names_its_file_and_drops_what_follows() {
    for (at, edit) in ["ix<Esc>", "x", "yyp"].iter().enumerate() {
        let (rig, host, mut tui, editor) = full(&format!("no-room-{at}"));
        let step = typed(&mut tui, edit);
        assert!(!matches!(step, Step::Quit(_)));
        assert_eq!(said(&mut tui), "E: edit refused: history full", "{edit}");
        assert_eq!(word(&host), "not written: \"a\"", "{edit}");
        assert!(editor.take_save_refused(), "{edit}");
        assert_eq!(lines(&mut tui)[0], "abc");
        typed(&mut tui, "l");
        assert_eq!(word(&host), "", "until the next key");
        assert_eq!(rig.disk("a"), b"abc\n");
    }
}

/// All of `keys` before the editor has run the first.
fn at_once(host: &Host, keys: &str) {
    put(host, &notation::keys(keys).unwrap());
}

fn put(host: &Host, keys: &[Key]) {
    let ctx = host.own();
    let path = "/self/dev/input/keyboard";
    let keyboard = cell::resolve(&ctx, ROOT, path).unwrap();
    let codes = keys.iter().flat_map(|key| key.code().to_le_bytes()).collect();
    ops::put(&ctx, keyboard, codes).unwrap();
}

pub fn read(host: &Host, name: &str) -> String {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, &format!("/self/vim/{name}")).unwrap();
    String::from_utf8(ops::bytes(&ctx, rd).unwrap()).unwrap()
}

const WAITS: &str = "Refused, keys are dropped until Esc; not written: \"a\"";

/// Keys behind the edit have run when the refusal comes: what they did went
/// with it. All that follows is dropped, until an Esc or Ctrl-C.
#[test]
fn no_key_runs_behind_a_refused_edit_until_esc() {
    for (at, (keys, rest)) in [
        (":", "wq<CR>"),
        ("/b", "<CR>x"),
        ("\"a", "yy"),
        ("d", "l:q!<CR>"),
        ("3", "x"),
        ("q", "a"),
        ("<C-w>", "s"),
        (",", "lx"),
        ("V", "ju"),
        ("i", "yy"),
        ("R", "yy"),
        ("x", "u"),
        ("0", "x"),
        ("/b<CR>", "x"),
        ("V<Esc>", "x"),
        ("V,", "lx"),
    ]
    .iter()
    .enumerate()
    {
        let end = ["<Esc>", "<C-c>", "<M-l>"][at % 3];
        let case = format!("{keys} {rest} {end}");
        let (rig, host, mut tui, _editor) = full(&format!("no-key-{at}"));
        typed(&mut tui, ":bind ,l normal x<CR>");
        at_once(&host, &format!("ix<Esc>{keys}"));
        tui.tick().unwrap();
        // The refusal of an edit comes when an Insert behind it has a key.
        assert!(!matches!(typed(&mut tui, rest), Step::Quit(_)), "{case}");
        assert_eq!(word(&host), WAITS, "{case}");
        assert_eq!(read(&host, "mode"), "normal\n", "{case}");
        assert_eq!(said(&mut tui), "E: edit refused: history full", "{case}");
        assert_eq!(read(&host, "recording"), "", "{case}");
        typed(&mut tui, end);
        // What the terminal reads together with the Esc is a key.
        if end != "<M-l>" {
            assert_eq!(word(&host), "not written: \"a\"", "{case}");
            typed(&mut tui, "l");
        }
        assert_eq!(word(&host), "", "{case}");
        assert_eq!(tui.frame(80, 24).unwrap().cursor, (0, 1), "{case}");
        assert_eq!(lines(&mut tui)[0], "abc", "{case}");
        assert_eq!(rig.disk("a"), b"abc\n", "{case}");
        assert_eq!(typed(&mut tui, ":cq<CR>"), Step::Quit(1), "{case}");
    }
}

/// A terminal reads an Esc and the key behind it as one.
#[test]
fn a_key_read_with_the_esc_is_behind_the_edit_too() {
    for (at, key) in ["0", "x", "d", "o"].iter().enumerate() {
        let (_rig, host, mut tui, _editor) = full(&format!("no-key-alt-{at}"));
        at_once(&host, &format!("ix<M-{key}>"));
        typed(&mut tui, "yy");
        assert_eq!(word(&host), WAITS, "{key}");
        assert_eq!(read(&host, "mode"), "normal\n", "{key}");
        assert_eq!(lines(&mut tui)[0], "abc", "{key}");
    }
}

/// The refusal can come with the Esc that ends an Insert opened behind the
/// edit. The Insert is closed then, so the next keys are no text.
#[test]
fn an_esc_that_brings_the_refusal_closes_the_insert() {
    // Text typed there brings the refusal, and the Esc is one of the keys
    // behind it.
    for (at, (open, rest, waits)) in [
        ("i", "<Esc>", false),
        ("A", "<Esc>", false),
        ("i", "<Esc>dd", true),
        ("A", "<Esc>dd", true),
        ("i", "yy<Esc>", true),
        ("R", "yy<Esc>", true),
        // The `o` brings it, so this Esc ends the wait.
        ("o", "yy<Esc>", false),
    ]
    .iter()
    .enumerate()
    {
        let case = format!("{open} {rest}");
        let (_rig, host, mut tui, _editor) = full(&format!("no-key-ins-{at}"));
        for keys in [&format!("ix<Esc>{open}"), *rest] {
            at_once(&host, keys);
            tui.tick().unwrap();
            tui.tick().unwrap();
        }
        assert_eq!(read(&host, "mode"), "normal\n", "{case}");
        assert_eq!(word(&host) == WAITS, *waits, "{case}");
        typed(&mut tui, if *waits { "<Esc>l" } else { "l" });
        assert_eq!(word(&host), "", "{case}");
        assert_eq!(lines(&mut tui)[0], "abc", "{case}");
    }
}

/// The terminal has dropped keys that the editor never saw.
#[test]
fn keys_that_the_terminal_dropped_count_too() {
    let (_rig, host, mut tui, editor) = full("no-key-late");
    typed(&mut tui, "ix<Esc>");
    editor.poll_writes(false);
    assert!(!editor.waiting());
    editor.keys_dropped();
    // The app asks this before it sleeps: the row changes at once.
    assert!(editor.waiting());
    tui.tick().unwrap();
    assert_eq!(word(&host), WAITS);
    typed(&mut tui, ":q!<CR>");
    assert_eq!(word(&host), WAITS);
    typed(&mut tui, "<Esc>l");
    assert_eq!(word(&host), "");
}

/// The macro has the command that was half typed, and its end.
#[test]
fn dropped_keys_are_in_no_recording() {
    let (_rig, host, mut tui, _editor) = full("no-key-recorded");
    typed(&mut tui, "qa");
    at_once(&host, "ix<Esc>:");
    tui.tick().unwrap();
    typed(&mut tui, "up<CR><Esc>lq");
    let macro_a = read(&host, "registers/a");
    assert_eq!(macro_a, "ix\u{1b}:\u{1b}l");
}

/// The `q` that ends a recording is one of the keys.
#[test]
fn a_recording_ends_behind_a_refused_edit() {
    let (_rig, host, mut tui, _editor) = full("no-room-recording");
    typed(&mut tui, "qa");
    at_once(&host, "ix<Esc>q");
    tui.tick().unwrap();
    assert_eq!(read(&host, "recording"), "");
}

/// The server had taken the first edit before the second was typed, so
/// what ran behind the first has nothing to do with this refusal.
#[test]
fn keys_behind_an_edit_that_the_server_took_start_no_wait() {
    for (at, behind) in ["", "0", "l"].iter().enumerate() {
        let (_rig, host, mut tui, _editor) =
            holding(&format!("no-key-taken-{at}"), "abc\n", 9);
        at_once(&host, &format!("ix<Esc>{behind}"));
        tui.tick().unwrap();
        tui.tick().unwrap();
        assert_eq!(lines(&mut tui)[0], "xabc", "{behind}");
        assert_eq!(word(&host), "", "{behind}");
        typed(&mut tui, "l");
        typed(&mut tui, "yyp");
        assert_eq!(said(&mut tui), "E: edit refused: history full", "{behind}");
        assert_eq!(word(&host), "not written: \"a\"", "{behind}");
    }
}

/// Nobody typed the keys of a macro for a text that is not there.
#[test]
fn a_macro_behind_its_own_refused_edit_starts_no_wait() {
    let (_rig, host, mut tui, _editor) = holding("no-key-macro", "abc\n", 9);
    typed(&mut tui, "qaix<Esc>lq");
    assert_eq!(lines(&mut tui)[0], "xabc");
    typed(&mut tui, "@a");
    tui.tick().unwrap();
    assert_eq!(said(&mut tui), "E: edit refused: history full");
    assert_eq!(word(&host), "not written: \"a\"");
    typed(&mut tui, "l");
    assert_eq!(word(&host), "");
}

/// A paste is an edit as `x` is, and behind an edit it is a key.
#[test]
fn a_paste_with_no_room_starts_a_wait_only_when_keys_follow() {
    for (at, before) in ["", "i"].iter().enumerate() {
        let (_rig, host, mut tui, editor) = full(&format!("no-paste-{at}"));
        typed(&mut tui, before);
        tui.key(editor.keep_paste("dd")).unwrap();
        typed(&mut tui, if before.is_empty() { "" } else { "<Esc>" });
        assert_eq!(said(&mut tui), "E: edit refused: history full", "{before}");
        assert_eq!(word(&host), "not written: \"a\"", "{before}");
        assert_eq!(lines(&mut tui)[0], "abc", "{before}");
    }
    let (_rig, host, mut tui, editor) = full("no-paste-behind");
    let paste = editor.keep_paste("dd");
    let mut codes = notation::keys("ix<Esc>").unwrap();
    codes.push(paste);
    put(&host, &codes);
    tui.tick().unwrap();
    typed(&mut tui, "yy");
    assert_eq!(word(&host), WAITS);
    assert_eq!(lines(&mut tui)[0], "abc");
}
