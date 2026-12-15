//! Read the size after the command line has given its row back.
use super::{Tui, Windows, common, read_current, size};

fn command(it: &Windows, tui: &mut Tui, height: u16, text: &str) {
    common::completed(&it.host, tui, &format!(":{text}"));
    let prompt = tui.frame(106, height).unwrap();
    assert!(prompt.lines.last().unwrap().contains(text));
    common::completed(&it.host, tui, "<CR>");
    tui.frame(106, height).unwrap();
}

fn counted(text: &str, height: u16, two: bool) {
    let (it, mut tui) = Windows::with_tui(&format!("rows-{text}"));
    tui.frame(106, height).unwrap();
    if two {
        command(&it, &mut tui, height, "vs");
    }
    let before = it.api(read_current).unwrap().window;
    let area = size(&it, before);
    command(&it, &mut tui, height, text);
    let after = it.api(read_current).unwrap().window;
    assert_ne!(before, after, "{text}");
    let given = size(&it, after);
    assert_eq!(given.cols, area.cols);
    assert_eq!(given.rows, 12, "{text} at {height}");
    assert_eq!(it.rows(before), area.rows - 13);
}

#[test]
fn split_gives_the_rows_typed_with_or_without_a_path() {
    for height in [30, 24] {
        for two in [false, true] {
            counted("12split", height, two);
            counted("12sp b", height, two);
        }
    }
}

#[test]
fn new_gives_the_rows_typed_with_or_without_a_path() {
    for height in [30, 24] {
        for two in [false, true] {
            counted("12new", height, two);
            counted("12new b", height, two);
        }
    }
}

#[test]
fn vertical_commands_keep_the_requested_columns() {
    for height in [30, 24] {
        let (it, mut tui) = Windows::with_tui("counted-columns");
        tui.frame(106, height).unwrap();
        let rows = it.rows(it.first);
        for (text, cols) in [("23vs", 23), ("12vnew", 12)] {
            command(&it, &mut tui, height, text);
            let given = size(&it, it.api(read_current).unwrap().window);
            assert_eq!(given.rows, rows);
            assert_eq!(given.cols, cols);
        }
    }
}

#[test]
fn a_binding_and_a_source_file_can_split_without_opening_a_prompt() {
    for height in [30, 24] {
        let (it, mut tui) = Windows::with_tui("rows-without-prompt");
        tui.frame(106, height).unwrap();
        let ctx = it.host.own();
        it.editor.line(&ctx, r#"bind X "12split""#).unwrap();
        common::completed(&it.host, &mut tui, "X");
        tui.frame(106, height).unwrap();
        assert_eq!(it.rows(it.api(read_current).unwrap().window), 12);
        common::completed(&it.host, &mut tui, "<C-w>o");
        tui.frame(106, height).unwrap();
        it.rig.file("commands", b"9new\n");
        it.editor.line(&ctx, "source commands").unwrap();
        tui.tick().unwrap();
        tui.frame(106, height).unwrap();
        assert_eq!(it.rows(it.api(read_current).unwrap().window), 9);
    }
}

#[test]
fn splitting_above_another_window_keeps_the_count() {
    for height in [30, 24] {
        let (it, mut tui) = Windows::with_tui("stacked-rows");
        tui.frame(106, height).unwrap();
        command(&it, &mut tui, height, "split");
        let previous = it.api(read_current).unwrap().window;
        command(&it, &mut tui, height, "8new");
        let added = it.api(read_current).unwrap().window;
        assert_ne!(added, previous);
        assert_eq!(it.rows(added), 8);
    }
}

fn through(route: &str, send: impl Fn(&Windows, &mut Tui, &str)) {
    for height in [30, 24] {
        let (it, mut tui) = Windows::with_tui(route);
        tui.frame(106, height).unwrap();
        for (keys, rows) in [
            ("12<C-w>s", 12),
            ("2<C-w>+", 14),
            ("<C-w>-", 13),
            ("12<C-w>_", 12),
            ("<C-w>=", u64::from(height / 2 - 1)),
        ] {
            send(&it, &mut tui, keys);
            tui.tick().unwrap();
            tui.frame(106, height).unwrap();
            let current = it.api(read_current).unwrap().window;
            assert_eq!(
                it.rows(current),
                rows,
                "{route} {keys} at {height} {}",
                it.editor.message()
            );
        }
    }
}

#[test]
fn window_keys_keep_their_sizes() {
    through("row-keys", |it, tui, keys| {
        common::completed(&it.host, tui, keys);
    });
}

#[test]
fn bound_window_keys_keep_their_sizes() {
    through("row-binding", |it, tui, keys| {
        let line = format!(r#"keys /self/dev/input/keyboard "{keys}""#);
        let bind = format!("bind X {line:?}");
        it.editor.line(&it.host.own(), &bind).unwrap();
        common::completed(&it.host, tui, "X");
    });
}

#[test]
fn sourced_window_keys_keep_their_sizes() {
    through("row-source", |it, _, keys| {
        let line = format!(r#"keys /self/dev/input/keyboard "{keys}""#);
        it.rig.file("commands", line.as_bytes());
        it.editor.line(&it.host.own(), "source commands").unwrap();
    });
}
