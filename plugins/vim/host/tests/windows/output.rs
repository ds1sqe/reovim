//! Output dismissal through the same keyboard and layout as file windows.
use super::{Windows, common, ops, read_current};

fn only_output(name: &str, setup: &str, only: &str, key: &str) {
    let (it, mut tui) = Windows::with_tui(name);
    common::completed(&it.host, &mut tui, setup);
    tui.frame(80, 23).unwrap();
    let origin = it.api(read_current).unwrap();
    let file = it.view(origin.window).over;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let output = it.api(read_current).unwrap().window;
    assert_ne!(output, origin.window);
    let listing = it.view(output).over;
    common::completed(&it.host, &mut tui, only);
    assert_eq!(it.view(origin.window).over, file);
    common::completed(&it.host, &mut tui, key);
    tui.frame(80, 23).unwrap();
    let after = it.api(read_current).unwrap();
    assert_eq!((after.tab, after.window), (origin.tab, origin.window));
    let root = it.tabs(|call| call.inspect(after.tab)).unwrap().root;
    assert_eq!(it.api(|call| call.node(root)).unwrap().window, origin.window);
    assert_eq!(it.view(origin.window).over, file);
    assert!(ops::info(&it.host.own(), listing).is_err());
}

#[test]
fn q_returns_to_the_last_file_tile_of_the_last_tab() {
    only_output("sole-tile", ":e b<CR>", "<C-w>o", "q");
}

#[test]
fn q_returns_to_the_last_file_tile_with_another_tab_open() {
    only_output("sole-second-tab", ":tabnew b<CR>", ":only<CR>", "q");
}

#[test]
fn escape_returns_to_the_file_after_window_mode_refuses_only() {
    only_output("sole-window-mode", ":e b<CR>", "<Space>wo<Esc>", "<Esc>");
}

#[test]
fn pending_output_keys_finish_the_vim_command() {
    for (command, cursor, pending) in [
        ("fq", 6, ""),
        ("tq", 5, ""),
        ("G$mqgg'q", 10, ""),
        ("G$mqgg`q", 15, ""),
        ("\"q", 0, "\"q"),
        ("@q", 1, ""),
        ("d<Esc>", 0, ""),
        (",q", 8, ""),
    ] {
        let (it, mut tui) = Windows::with_tui("output-pending");
        it.rig.file("rows", b"start q\n  last q\n");
        common::completed(&it.host, &mut tui, ":bind ,q 2<CR>qqlq");
        common::completed(&it.host, &mut tui, ":cat rows<CR>");
        let output = it.api(read_current).unwrap().window;
        common::completed(&it.host, &mut tui, command);
        let window = it.api(read_current).unwrap().window;
        assert_eq!(window, output, "{command}");
        assert_eq!(it.view(window).cursor, cursor, "{command}");
        assert_eq!(common::cat(&it.host, "pending"), pending, "{command}");
    }
}

#[test]
fn q_in_output_stops_a_recording_started_in_the_file() {
    let (it, mut tui) = Windows::with_tui("output-recording");
    common::completed(&it.host, &mut tui, ":ls<CR><C-w>kqa<C-w>j");
    let output = it.api(read_current).unwrap().window;
    assert_ne!(output, it.first);
    assert_eq!(common::cat(&it.host, "recording"), "a\n");
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, output);
    assert_eq!(common::cat(&it.host, "recording"), "");
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
}

#[test]
fn escape_closes_output_while_the_file_macro_keeps_recording() {
    let (it, mut tui) = Windows::with_tui("output-recording-escape");
    common::completed(&it.host, &mut tui, "qa:ls<CR>");
    let output = it.api(read_current).unwrap().window;
    assert_ne!(output, it.first);
    common::completed(&it.host, &mut tui, "<Esc>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.api(|call| call.inspect(output)).is_err());
    assert_eq!(common::cat(&it.host, "recording"), "a\n");
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(common::cat(&it.host, "recording"), "");
    assert_eq!(common::cat(&it.host, "registers/a"), ":ls\r\x1b");
}

#[test]
fn deleting_the_listing_origin_selects_the_same_neighbour_as_bdelete() {
    for listing in [false, true] {
        let (it, mut tui) = Windows::with_tui("output-origin-neighbour");
        it.rig.file("c", b"next\n");
        it.rig.file("d", b"last\n");
        it.rig.file("temporary", b"alternate\n");
        // Remove b's alternate while keeping a listed on its left.
        common::completed(&it.host, &mut tui, ":e temporary<CR>:e b<CR>");
        common::completed(&it.host, &mut tui, ":bd 1<CR>");
        let origin = it.view(it.first).over;
        let ctx = it.host.own();
        let draft = |name| {
            reovim_client_region::drafted(&ctx, Some(it.source(name))).unwrap()
        };
        let next = draft("c");
        draft("d");
        if listing {
            common::completed(&it.host, &mut tui, ":ls<CR><C-w>o:bd 2<CR>q");
        } else {
            common::completed(&it.host, &mut tui, ":bd<CR>");
        }
        tui.frame(80, 23).unwrap();
        let current = it.api(read_current).unwrap().window;
        assert!(ops::info(&ctx, origin).is_err());
        assert_eq!(it.view(current).over, next, "listing = {listing}");
    }
}

#[test]
fn a_deleted_origin_buffer_uses_the_alternate_then_next_listed_file() {
    for alternate in [true, false] {
        let (it, mut tui) = Windows::with_tui("output-deleted-file");
        let ctx = it.host.own();
        let draft = |name| {
            reovim_client_region::drafted(&ctx, Some(it.source(name))).unwrap()
        };
        let first = it.view(it.first).over;
        let next = draft("b");
        let (original, replacement, number) = if alternate {
            common::completed(&it.host, &mut tui, ":e b<CR>");
            (next, first, "1")
        } else {
            (first, next, "0")
        };
        common::completed(&it.host, &mut tui, ":ls<CR>");
        let listing = it.api(read_current).unwrap().window;
        common::completed(&it.host, &mut tui, &format!(":bd {number}<CR>"));
        assert!(ops::info(&ctx, original).is_err());
        assert_eq!(it.api(read_current).unwrap().window, listing);
        common::completed(&it.host, &mut tui, "q");
        assert_eq!(it.view(it.first).over, replacement);
    }
}

#[test]
fn dismissing_output_without_a_file_opens_a_fresh_unnamed_buffer() {
    let (it, mut tui) = Windows::with_tui("output-no-files");
    let original = it.view(it.first).over;
    common::completed(&it.host, &mut tui, ":ls<CR><C-w>o:bd 0<CR>");
    let output = it.api(read_current).unwrap();
    let listing = it.view(output.window).over;
    assert!(ops::info(&it.host.own(), original).is_err());
    common::completed(&it.host, &mut tui, "q");
    let status = tui.frame(80, 23).unwrap().status;
    assert!(status.starts_with("[No Name]"), "{status}");
    let current = it.api(read_current).unwrap();
    assert_eq!((current.tab, current.window), (output.tab, it.first));
    assert!(ops::info(&it.host.own(), listing).is_err());
    common::completed(&it.host, &mut tui, "ifresh<Esc>");
    assert_eq!(it.editor.text(), "fresh");
}

#[test]
fn enter_takes_the_jump_in_the_origin_and_closes_the_listing() {
    let (it, mut tui) = Windows::with_tui("output-take-jump");
    common::completed(&it.host, &mut tui, "j:e b<CR>:jumps<CR>");
    let listing = it.api(read_current).unwrap().window;
    assert_ne!(listing, it.first);
    common::completed(&it.host, &mut tui, "j$<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.api(|call| call.inspect(listing)).is_err());
    assert_eq!(common::cat(&it.host, "point").trim(), "/a:2");
}

#[test]
fn a_padded_jumps_command_still_opens_a_jump_listing() {
    let (it, mut tui) = Windows::with_tui("output-padded-jumps");
    common::completed(&it.host, &mut tui, "j:e b<CR>:  jumps<CR>");
    common::completed(&it.host, &mut tui, "j$<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(common::cat(&it.host, "point").trim(), "/a:2");
}

#[test]
fn enter_in_plain_output_keeps_its_vim_binding() {
    let (it, mut tui) = Windows::with_tui("output-plain-enter");
    common::completed(&it.host, &mut tui, ":bind <lt>Enter> 2<CR>:cat a<CR>");
    let listing = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<CR>");
    assert_eq!(it.api(read_current).unwrap().window, listing);
    assert_eq!(it.view(listing).cursor, 6);
}

#[test]
fn listing_title_spans_the_file_split_and_dismissal_keeps_its_origin() {
    let (it, mut tui) = Windows::with_tui("placed-list");
    common::completed(&it.host, &mut tui, ":vsplit b<CR>");
    let origin = it.api(read_current).unwrap().window;
    let view = it.view(origin);
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let frame = tui.frame(80, 23).unwrap();
    let title = frame.lines.iter().position(|row| row.trim_end() == ":ls");
    assert!(title.is_some(), "{:?}", frame.lines);
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, origin);
    assert_eq!(it.view(origin).cursor, view.cursor);
    assert_eq!(it.view(origin).top, view.top);
}
