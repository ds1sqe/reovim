//! Window-top values captured from clean nvim v0.12.6.

use super::{Windows, common};
use reovim_client_api::windows::{pointer, pointer_rows};
use reovim_kernel_interface::{Calls, Rights};
use reovim_sdk::{cell, encode, ops, walk::ROOT};

#[test]
fn scroll_commands_match_captured_nvim_counts_edges_and_scrolloff() {
    let mut mismatches = Vec::new();
    for (index, line) in include_str!("scroll_reference.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .enumerate()
    {
        let fields: Vec<_> = line.split('\t').collect();
        let number = |i: usize| fields[i].parse::<u64>().unwrap();
        let (it, mut tui) = Windows::with_tui(&format!("scroll-ref-{index}"));
        it.rig.file("long", "  line-000 text\n".repeat(100).as_bytes());
        common::completed(
            &it.host,
            &mut tui,
            ":set noscrollbar<CR>:edit long<CR>",
        );
        tui.frame(80, 23).unwrap();
        seek(&it, number(2) - 1);
        tui.tick().unwrap();
        common::completed(
            &it.host,
            &mut tui,
            &format!("{}G05l:set so={}<CR>", number(1), number(0)),
        );
        tui.frame(80, 23).unwrap();
        common::completed(&it.host, &mut tui, fields[3]);
        let frame = tui.frame(80, 23).unwrap();
        let view = it.view(it.first);
        let actual = (view.cursor / 16 + 1, view.top / 16 + 1);
        let expected = (number(4), number(5));
        let painted = actual.0.saturating_sub(u64::from(frame.cursor.0));
        if actual != expected || painted != expected.1 || view.cursor % 16 != 5
        {
            mismatches.push(format!(
                "{line}: got {actual:?}, painted={painted}, view={view:?}, \
                first={:?}",
                frame.lines.first()
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

fn seek(it: &Windows, row: u64) {
    let ctx = it.host.own();
    let layout = cell::resolve(&ctx, it.first, "layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let metrics = pointer_rows::Call(&mut calls, h).metrics().unwrap();
    ops::close(&ctx, h).unwrap();
    let event = pointer::Event {
        seq: 0,
        when: 0,
        source: ROOT,
        window: it.first,
        mapping: metrics.stamp.mapping,
        row: i64::try_from(row).unwrap(),
        col: 0,
        action: 4,
        button: 0,
        modifiers: 0,
        dy: 0,
        dx: 0,
        host_momentum: false,
    };
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/input/pointer").unwrap();
    ops::put(&ctx, rd, encode(&event)).unwrap();
}

#[test]
fn scroll_commands_keep_wrapped_row_tops_inside_a_logical_line() {
    let (it, mut tui) = Windows::with_tui("scroll-wrapped-top");
    it.rig.file("long", b"abcdefghijklmnopqrstuvwxyz0123456789\nnext\n");
    common::completed(
        &it.host,
        &mut tui,
        ":set noscrollbar wrap showbreak= nobreakindent<CR>:edit long<CR>",
    );
    tui.frame(8, 6).unwrap();
    for (command, top, cursor) in [
        ("<C-e>", 8, 8),
        ("<C-d>", 24, 24),
        ("zt", 24, 24),
        ("zz", 8, 24),
        ("zb", 0, 24),
    ] {
        common::completed(&it.host, &mut tui, command);
        tui.frame(8, 6).unwrap();
        let view = it.view(it.first);
        assert_eq!((view.top, view.cursor), (top, cursor), "{command}");
    }
}

#[test]
fn visual_scrolling_matches_nvim_and_keeps_the_selection_anchor() {
    let text = "  line-000 text\n".repeat(100);
    for (index, line) in include_str!("visual_scroll_reference.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .enumerate()
    {
        let fields: Vec<_> = line.split('\t').collect();
        let number = |i: usize| fields[i].parse::<usize>().unwrap();
        let (it, mut tui) =
            Windows::with_tui(&format!("visual-scroll-{index}"));
        it.rig.file("long", text.as_bytes());
        common::completed(
            &it.host,
            &mut tui,
            ":set noscrollbar<CR>:edit long<CR>",
        );
        tui.frame(80, 23).unwrap();
        seek(&it, 29);
        tui.tick().unwrap();
        common::completed(
            &it.host,
            &mut tui,
            &format!("40G05l:set so={}<CR>", number(0)),
        );
        tui.frame(80, 23).unwrap();
        common::completed(
            &it.host,
            &mut tui,
            &format!("{}{}", fields[1], fields[2]),
        );
        let frame = tui.frame(80, 23).unwrap();
        let view = it.view(it.first);
        assert_eq!(
            (view.cursor / 16 + 1, view.top / 16 + 1),
            (
                u64::try_from(number(3)).unwrap(),
                u64::try_from(number(4)).unwrap()
            ),
            "{line}"
        );
        assert_eq!(
            view.cursor / 16 + 1 - u64::from(frame.cursor.0),
            u64::try_from(number(4)).unwrap(),
            "{line}"
        );
        let mode = if fields[1] == "v" { "visual" } else { "visual line" };
        assert_eq!(common::cat(&it.host, "mode").trim(), mode);
        common::completed(&it.host, &mut tui, "y");
        let cursor = (number(3) - 1) * 16 + 5;
        let anchor = (number(5) - 1) * 16 + number(6);
        let (from, to) = if fields[1] == "v" {
            (anchor.min(cursor), anchor.max(cursor) + 1)
        } else {
            ((number(3).min(number(5)) - 1) * 16, number(3).max(number(5)) * 16)
        };
        assert_eq!(
            common::cat(&it.host, "registers/\""),
            text[from..to],
            "{line}"
        );
    }
}
