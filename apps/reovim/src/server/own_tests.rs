//! Whose an edit is, when the server falls silent on it. A Hex view asks
//! once more after its edit, for the bytes as they are shown then.

use super::*;

/// More than the asks that follow one edit.
const ASKS: u8 = 12;

/// A silence before that second answer is no edit of another Client, and
/// what is typed next is kept.
#[test]
fn an_edit_whose_view_is_not_answered_stays_our_own() {
    for cut in 0..ASKS {
        let name = format!("own-{cut}");
        let (rig, ()) =
            beside_silence(&name, b"abc\n", move |host, tui, at| {
                typed(tui, ":mount hex<CR>10l");
                at.store(CUTS + cut, Ordering::SeqCst);
                typed(tui, "r7");
                turn(host, tui);
                typed(tui, "lr5");
                at.store(SPEAKS, Ordering::SeqCst);
                turns(host, tui);
                let shown = tui.frame(80, 24).unwrap().status;
                assert!(!shown.contains("W12"), "{cut} asks: {shown}");
                typed(tui, ":w<CR>");
                written(host, tui);
            });
        assert_eq!(rig.disk("file"), b"ubc\n", "{cut} asks");
    }
}

/// The edit of another Client in that silence is told of at the next edit.
/// The ones refused with it do not keep `:e!` from taking the other text.
#[test]
fn an_edit_of_another_in_that_silence_is_told_and_taken() {
    for cut in 0..ASKS {
        let name = format!("theirs-{cut}");
        beside_silence(&name, b"abc\n", move |host, tui, at| {
            typed(tui, ":w other<CR>");
            written(host, tui);
            typed(tui, ":e other<CR>:mount hex<CR>10l");
            at.store(CUTS + cut, Ordering::SeqCst);
            typed(tui, "r7");
            turn(host, tui);
            typed(tui, "lr5");
            at.store(PEERS, Ordering::SeqCst);
            turns(host, tui);
            typed(tui, "lr5");
            turns(host, tui);
            let shown = tui.frame(80, 24).unwrap().status;
            assert!(shown.contains("W12"), "{cut} asks: {shown}");
            typed(tui, ":e!<CR>");
            turns(host, tui);
            let shown = tui.frame(80, 24).unwrap();
            let theirs = shown.lines[0].contains("5045 4552");
            assert!(theirs, "{cut} asks: {}", shown.lines[0]);
        });
    }
}

/// So many edits, each sent by itself. The last of an even number is `B`.
fn replaced(host: &Host, tui: &mut Tui, edits: usize) {
    for edit in 0..edits {
        typed(tui, ["rA", "rB"][edit % 2]);
        turn(host, tui);
    }
}

/// Edits of a silence behind the edit of another Client, also more than find
/// room on their way: a forced save writes them all the same.
#[test]
fn a_forced_save_does_not_wait_for_refused_edits() {
    for edits in [2, 300] {
        let name = format!("refused-{edits}");
        beside_silence(&name, b"abc\n", move |host, tui, at| {
            typed(tui, ":w other<CR>");
            written(host, tui);
            typed(tui, ":e other<CR>");
            turns(host, tui);
            at.store(SILENT, Ordering::SeqCst);
            replaced(host, tui, edits);
            at.store(PEERS, Ordering::SeqCst);
            turns(host, tui);
            let shown = tui.frame(80, 24).unwrap().status;
            assert!(shown.contains("W12"), "{edits} edits: {shown}");
            typed(tui, ":w!<CR>");
            written(host, tui);
            let shown = tui.frame(80, 24).unwrap();
            assert_eq!(shown.lines[0].trim(), "Bbc", "{edits} edits");
        });
    }
}
