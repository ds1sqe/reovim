//! `:w >> NAME` of an editor that is attached to a server.

use super::*;

/// The server has the lines and says nothing for a while. They are behind
/// those of the file once, however often the editor asks.
#[test]
fn lines_that_a_silent_server_got_are_appended_once() {
    for (keys, name, has) in [
        (":w >> other<CR>", "other", &b"abc\nbc\n"[..]),
        (":w >><CR>", "file", b"abc\nbc\n"),
    ] {
        let test = format!("append-{name}");
        let (rig, ()) =
            beside_silence(&test, b"abc\n", move |host, tui, at| {
                typed(tui, ":w other<CR>");
                written(host, tui);
                typed(tui, "x");
                turns(host, tui);
                at.store(GETS, Ordering::SeqCst);
                typed(tui, keys);
                assert_eq!(at.load(Ordering::SeqCst), SILENT, "{keys}");
                turns(host, tui);
                at.store(SPEAKS, Ordering::SeqCst);
                save_ends(host, tui);
                let shown = tui.frame(80, 24).unwrap().status;
                assert!(shown.contains("appended"), "{shown}");
            });
        assert_eq!(rig.disk(name), has, "{keys}");
    }
}

/// Nothing starts while the server is silent, and the row says why.
#[test]
fn a_silent_server_is_named_and_nothing_is_appended() {
    let (rig, ()) = beside_silence("append-none", b"abc\n", |host, tui, at| {
        typed(tui, ":w other<CR>");
        written(host, tui);
        at.store(SILENT, Ordering::SeqCst);
        typed(tui, ":w >> other<CR>");
        let shown = tui.frame(80, 24).unwrap().status;
        assert!(shown.contains("the server does not answer"), "{shown}");
        at.store(SPEAKS, Ordering::SeqCst);
        turns(host, tui);
    });
    assert_eq!(rig.disk("other"), b"abc\n");
}
