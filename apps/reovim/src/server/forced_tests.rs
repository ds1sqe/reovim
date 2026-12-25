//! A save that the server gets, and somebody else changes the file before
//! the server lands it. The row could tell of nothing yet, so nothing is
//! written over, and the next `!` goes through.

use super::*;
use reovim_sdk::{cell, walk::ROOT};

const CHANGED: &str = "The file has been changed";

/// `open` and `edit` typed, then `save` as the server falls silent and the
/// file changes as `change` has it. Returns the disk after the late word
/// and after `again`.
fn cut(
    name: &str,
    file: &[u8],
    keys: [&'static str; 2],
    (change, save, again): (u8, &'static str, &'static str),
) -> (Vec<u8>, Vec<u8>) {
    let (rig, first) = beside_silence(name, file, move |host, tui, at| {
        for keys in keys {
            typed(tui, keys);
            turns(host, tui);
        }
        at.store(change, Ordering::SeqCst);
        unknown(host, tui, at, save);
        at.store(SPEAKS, Ordering::SeqCst);
        let word = if change == REMOVES { " written" } else { CHANGED };
        says(host, tui, word);
        let first = disk(host, "file");
        typed(tui, "<Esc>");
        typed(tui, again);
        written(host, tui);
        first
    });
    (first, rig.disk("file"))
}

fn disk(host: &Host, name: &str) -> Vec<u8> {
    let ctx = host.own();
    let path = format!("/module/fs/root/{name}");
    let file = cell::resolve(&ctx, ROOT, &path).unwrap();
    ops::bytes(&ctx, file).unwrap()
}

/// Turns until the row says `word`.
fn says(host: &Host, tui: &mut Tui, word: &str) {
    let end = Instant::now() + DISK_WAIT;
    let mut shown = String::new();
    while !shown.contains(word) || shown.contains("not known") {
        assert!(Instant::now() < end, "{word}: {shown}");
        turn(host, tui);
        shown = tui.frame(80, 24).unwrap().lines.join("");
    }
}

const THEIRS: &[u8] = b"theirs\n";

#[test]
fn a_text_is_not_written_over_a_change_that_came_meanwhile() {
    for (at, case) in [
        (MEETS, ":w<CR>", ":w!<CR>"),
        (MEETS, ":w!<CR>", ":w!<CR>"),
        (SWAPS, ":w!<CR>", ":w!<CR>"),
        (MEETS, ":1,1w!<CR>", ":w!<CR>"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("met-text-{at}");
        let (first, last) = cut(&name, b"abc\n", ["", "x"], case);
        assert_eq!(first, THEIRS, "{case:?}");
        assert_eq!(last, b"bc\n", "{case:?}");
    }
}

#[test]
fn a_hex_view_is_not_written_over_a_change_that_came_meanwhile() {
    let case = (SWAPS, ":w!<CR>", ":w!<CR>");
    let keys = [":mount hex<CR>10l", "r5"];
    let (first, last) = cut("met-hex", b"OPQRSTUV\n", keys, case);
    assert_eq!(first, THEIRS);
    assert_eq!(last, b"_PQRSTUV\n");
}

#[test]
fn a_paged_file_is_not_written_over_a_change_that_came_meanwhile() {
    let mut file = vec![b'x'; 65 << 20];
    file[..8].copy_from_slice(b"OPQRSTUV");
    let case = (SWAPS, ":w!<CR>", ":w!<CR>");
    let keys = [":mount hex<CR>10l", "r5"];
    let (first, last) = cut("met-paged", &file, keys, case);
    assert_eq!(first, THEIRS);
    file[0] = b'_';
    assert!(last == file, "{:?}", &last[..8]);
}

/// A file that is gone has nothing to write over.
#[test]
fn a_file_deleted_meanwhile_is_written() {
    let case = (REMOVES, ":w!<CR>", ":w<CR>");
    let (first, last) = cut("met-gone", b"abc\n", ["", "x"], case);
    assert_eq!((&*first, &*last), (&b"bc\n"[..], &b"bc\n"[..]));
}

/// The change is found also where the file is open by a link to it.
#[test]
fn a_link_is_not_written_over_a_change_that_came_meanwhile() {
    let (rig, ()) = beside_silence("met-link", b"abc\n", |host, tui, at| {
        typed(tui, ":e link<CR>x");
        turns(host, tui);
        at.store(MEETS, Ordering::SeqCst);
        typed(tui, ":w!<CR>");
        falls_silent(host, tui, at);
        at.store(SPEAKS, Ordering::SeqCst);
        says(host, tui, CHANGED);
    });
    assert_eq!(rig.disk("file"), THEIRS);
}

/// `:wa!` writes the two others, and the row names the changed one.
#[test]
fn every_other_file_is_written_beside_a_change_that_came_meanwhile() {
    let (rig, ()) = beside_silence("met-all", b"abc\n", |host, tui, at| {
        for copy in ["b", "c"] {
            typed(tui, &format!(":w {copy}<CR>"));
            written(host, tui);
        }
        typed(tui, "x:e b<CR>x:e c<CR>x");
        turns(host, tui);
        at.store(MEETS, Ordering::SeqCst);
        typed(tui, ":wa!<CR>");
        falls_silent(host, tui, at);
        at.store(SPEAKS, Ordering::SeqCst);
        says(host, tui, CHANGED);
        let shown = tui.frame(80, 24).unwrap().lines.join("");
        assert!(shown.contains("\"file\""), "{shown}");
        assert_eq!(disk(host, "file"), THEIRS);
        for copy in ["b", "c"] {
            assert_eq!(disk(host, copy), b"bc\n", "{copy}");
        }
        typed(tui, "<Esc>:wa!<CR>");
        let end = Instant::now() + DISK_WAIT;
        while disk(host, "file") != b"bc\n" {
            assert!(Instant::now() < end, "the next `!` wrote nothing");
            turn(host, tui);
        }
    });
    assert_eq!(rig.disk("file"), b"bc\n");
}

/// A forced write asks a silent server first what it would go over. It
/// writes nothing, and once the server speaks the row tells of the edit.
#[test]
fn a_forced_save_of_a_silent_server_goes_over_nothing_unasked() {
    let (rig, ()) = beside_silence("behind-over", b"abc\n", |host, tui, at| {
        behind(host, tui, at);
        at.store(SILENT, Ordering::SeqCst);
        for save in [":w!", ":wa!", ":wq!"] {
            let step = typed(tui, &format!("<Esc>{save}<CR>"));
            assert_ne!(step, reovim_client_tui::Step::Quit(0), "{save}");
            let shown = tui.frame(80, 24).unwrap().status;
            let named = "\"other\": the server does not answer";
            assert!(shown.contains(named), "{save} {shown}");
        }
        // A newer edit, which no row has told of.
        at.store(PEERS, Ordering::SeqCst);
        turns(host, tui);
        for (save, word) in [(":w!", "W12: "), (":w!", "written over edits")] {
            typed(tui, &format!("<Esc>{save}<CR>"));
            save_ends(host, tui);
            let shown = tui.frame(80, 24).unwrap().status;
            assert!(shown.contains(word), "{shown}");
        }
    });
    assert_eq!(rig.disk("other"), b"Bbc\n");
}
