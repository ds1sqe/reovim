//! `:set upstream` beside a server that falls silent in the middle.

use super::*;
use reovim_client_tui::Step;

const LINES: &str = ":1,1w!<CR>";
const OVER: &str = "written over edits elsewhere: u shows them";
/// More than an edit of the other Client leads to, so that the last silence
/// cuts nothing.
const ASKS: u8 = 18;

fn other(host: &Host, tui: &mut Tui, upstream: &str) {
    typed(tui, ":w other<CR>");
    written(host, tui);
    typed(tui, &format!(":e other<CR>:set upstream={upstream}<CR>"));
    turns(host, tui);
}

fn first(tui: &mut Tui) -> (String, String) {
    let shown = tui.frame(80, 24).unwrap();
    (shown.lines[0].trim().into(), shown.status)
}

/// Turns until the text is `wanted` or the row has it.
fn shows(host: &Host, tui: &mut Tui, wanted: &str) {
    let end = Instant::now() + DISK_WAIT;
    let shown =
        |(text, row): (String, String)| text == wanted || row.contains(wanted);
    while !shown(first(tui)) {
        assert!(Instant::now() < end, "{wanted} {:?}", first(tui));
        turn(host, tui);
    }
}

/// As [`shows`], behind a silence that cut nothing.
fn uncut(host: &Host, tui: &mut Tui, cut: u8, wanted: &str) {
    if cut + 1 == ASKS {
        shows(host, tui, wanted);
    }
}

/// Turns until the row tells of the edit of the other Client.
fn told(host: &Host, tui: &mut Tui) {
    let end = Instant::now() + DISK_WAIT;
    let tells = |row: &str| row.contains("keeps mine") || row.contains("W12");
    while !tells(&first(tui).1) {
        assert!(Instant::now() < end, "{:?}", first(tui));
        turn(host, tui);
    }
}

/// The text of the other Client is shown once the server speaks, whichever
/// ask the silence cuts.
#[test]
fn a_followed_text_is_shown_after_a_silence() {
    beside_silence("follow-cut", b"abc\n", |host, tui, at| {
        other(host, tui, "follow");
        for cut in 0..ASKS {
            at.store(PEER_CUTS + cut, Ordering::SeqCst);
            turns(host, tui);
            uncut(host, tui, cut, "PEER abc");
            at.store(SPEAKS, Ordering::SeqCst);
            shows(host, tui, "PEER abc");
            typed(tui, "5x");
            turns(host, tui);
            assert_eq!(first(tui).0, "abc", "{cut} {:?}", first(tui));
            typed(tui, ":w<CR>");
            written(host, tui);
        }
    });
}

/// An edit over the text of the other Client is told, and so is its save,
/// whichever ask the silence cuts. One `u` shows the other text.
#[test]
fn an_edit_that_is_kept_across_a_silence_tells_what_it_is_over() {
    for cut in 0..ASKS {
        let name = format!("keep-cut-{cut}");
        beside_silence(&name, b"abc\n", move |host, tui, at| {
            other(host, tui, "keep");
            at.store(SILENT, Ordering::SeqCst);
            typed(tui, "rB");
            at.store(PEER_CUTS + cut, Ordering::SeqCst);
            turns(host, tui);
            uncut(host, tui, cut, "keeps mine");
            at.store(SPEAKS, Ordering::SeqCst);
            told(host, tui);
            assert_eq!(first(tui).0, "Bbc", "{cut}");
            typed(tui, ":w<CR>");
            shows(host, tui, OVER);
            typed(tui, "u");
            shows(host, tui, "PEER abc");
        });
    }
}

/// Nobody can have read the row of a `save` yet, so the quit says it again.
fn stays_once(host: &Host, tui: &mut Tui, save: &str) {
    if save == LINES {
        return; // They leave the text unsaved.
    }
    typed(tui, "<Esc>:nosuch<CR>");
    assert_ne!(typed(tui, "<Esc>:q<CR>"), Step::Quit(0), "{save}");
    assert!(first(tui).1.contains(OVER), "{save} {:?}", first(tui));
    let end = Instant::now() + DISK_WAIT;
    let mut step = typed(tui, ":q<CR>");
    // A server unheard for a moment puts the quit off to a later turn.
    while step != Step::Quit(0) {
        assert!(Instant::now() < end, "{save} {:?}", first(tui));
        host.poll_owned();
        host.serve();
        step = tui.tick().unwrap();
    }
}

#[test]
fn a_kept_edit_saved_across_a_silence_stays_once_to_tell() {
    for save in [":w<CR>", ":wq<CR>", LINES] {
        let name = format!("keep-save-{}", save.len());
        let (rig, ()) =
            beside_silence(&name, b"abc\n", move |host, tui, at| {
                other(host, tui, "keep");
                at.store(SILENT, Ordering::SeqCst);
                typed(tui, "rB");
                at.store(PEERS, Ordering::SeqCst);
                turns(host, tui);
                shows(host, tui, "keeps mine");
                at.store(GETS, Ordering::SeqCst);
                typed(tui, save);
                let shown = first(tui).1;
                assert!(shown.contains("not known"), "{save} {shown}");
                at.store(SPEAKS, Ordering::SeqCst);
                shows(host, tui, OVER);
                stays_once(host, tui, save);
            });
        assert_eq!(rig.disk("other"), b"Bbc\n", "{save}");
    }
}
