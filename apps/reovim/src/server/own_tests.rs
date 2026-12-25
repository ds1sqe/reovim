//! Whose an edit is, when the server falls silent on it.

use super::*;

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
