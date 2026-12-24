//! Tool windows share the Client's geometry and input routing.

use super::{Windows, common, empty, read_current, windows};
use reovim_client_api::{open, window};
use reovim_kernel_interface::{Calls, Error, Rd};
use reovim_sdk::{cell, decode, look, ops, walk::ROOT};

pub fn place(it: &Windows, name: &str, lines: u64) -> Result<Rd, Error> {
    it.api(|c| {
        c.place(windows::Place {
            origin: it.first,
            ask: open::Ask {
                target: it.view(it.first).over,
                name: name.into(),
                plugin: "vim".into(),
                ..empty()
            },
            place: name.into(),
            content_lines: lines,
            retain: false,
        })
    })
}

fn size(it: &Windows, window: Rd) -> window::Size {
    let ctx = it.host.own();
    decode(
        &ops::bytes(&ctx, ops::lookup(&ctx, window, "size").unwrap()).unwrap(),
    )
    .unwrap()
}

#[test]
fn side_and_bottom_share_the_tab_and_resize_at_their_breakpoints() {
    let (it, mut tui) = Windows::with_tui("side-bottom");
    let side = place(&it, "side", 1).unwrap();
    let bottom = place(&it, "bottom", 2).unwrap();
    assert_eq!(place(&it, "side", 1), Err(Error::Busy));
    assert_eq!(place(&it, "bottom", 1), Err(Error::Busy));
    let frame = tui.frame(100, 30).unwrap();
    assert_eq!(size(&it, side).cols, 40);
    assert_eq!(size(&it, bottom), window::Size { cols: 100, rows: 2 });
    assert!(frame.lines.iter().any(|line| line.starts_with("side ")));
    assert!(frame.lines.iter().any(|line| line.trim_end() == "bottom"));
    assert_eq!(size(&it, it.first).cols, 60);
    it.focus(side);
    let frame = tui.frame(59, 20).unwrap();
    assert_eq!(frame.lines[0].trim_end(), "side");
    assert_eq!(size(&it, side), window::Size { cols: 59, rows: 18 });
    assert_eq!(it.api(read_current).unwrap().window, side);
    it.focus(it.first);
    assert_eq!(it.api(read_current).unwrap().window, side);
    tui.frame(60, 20).unwrap();
    assert_eq!(size(&it, side).cols, 40);
    it.focus(it.first);
    it.api(|c| c.close(side)).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    tui.frame(60, 20).unwrap();
    assert_eq!(size(&it, it.first).cols, 60);
}

#[test]
fn modal_output_dims_the_file_and_contains_pointer_and_key_input() {
    let (it, mut tui) = Windows::with_tui("modal-output");
    common::completed(&it.host, &mut tui, ":set output=float<CR>");
    assert_eq!(it.editor.message(), "output: float");
    tui.pointer(super::scroll::packet(1, 2, 1, 0)).unwrap();
    tui.tick().unwrap();
    let origin = it.view(it.first);
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let modal = it.api(read_current).unwrap().window;
    let frame = tui.frame(100, 30).unwrap();
    assert_eq!(size(&it, modal), window::Size { cols: 80, rows: 23 });
    assert_eq!(&frame.lines[3][10..13], ":ls");
    assert!(frame.runs[0].iter().any(|r| r.style & look::DIM != 0));
    assert!(frame.runs[3].iter().any(|r| {
        r.from <= 10
            && 10 < r.to
            && r.style & look::BOLD != 0
            && r.style & look::DIM == 0
    }));
    for (action, dy) in [(0, 0), (2, 0), (1, 0), (3, 4)] {
        tui.pointer(super::scroll::packet(0, 1, action, dy)).unwrap();
        tui.tick().unwrap();
    }
    common::completed(&it.host, &mut tui, "<C-w>wj");
    assert_eq!(it.api(read_current).unwrap().window, modal);
    assert_eq!(it.view(it.first).cursor, origin.cursor);
    assert_eq!(it.view(it.first).top, origin.top);
    let frame = tui.frame(59, 12).unwrap();
    assert_eq!(frame.lines[0].trim_end(), ":ls");
    assert_eq!(size(&it, modal), window::Size { cols: 59, rows: 10 });
    common::completed(&it.host, &mut tui, "<Esc>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    let frame = tui.frame(100, 30).unwrap();
    assert!(frame.runs[0].iter().all(|r| r.style & look::DIM == 0));
}

#[test]
fn closing_an_unfocused_tool_keeps_the_users_new_view_and_focus() {
    let (it, mut tui) = Windows::with_tui("close-unfocused");
    let second = it.split();
    it.focus(it.first);
    let side = place(&it, "side", 1).unwrap();
    it.focus(it.first);
    common::completed(&it.host, &mut tui, "G$");
    let changed = it.view(it.first);
    it.focus(second);
    it.api(|c| c.close(side)).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, second);
    assert_eq!(it.view(it.first).cursor, changed.cursor);
    assert_eq!(it.view(it.first).top, changed.top);
}

#[test]
fn an_attached_preview_loses_its_cells_below_one_hundred_columns() {
    let (it, mut tui) = Windows::with_tui("place-preview");
    let view = it.split();
    let modal = place(&it, "float", 1).unwrap();
    it.api(|c| {
        c.floating(windows::Float {
            window: view,
            anchor: modal,
            at: 0,
            corner: 0,
            row: 2,
            col: 3,
            width: 10,
            height: 3,
            z: 50,
            focusable: false,
            mouse: true,
        })
    })
    .unwrap();
    it.api(|c| {
        c.show(windows::Show {
            window: view,
            ask: open::Ask {
                target: it.source("b"),
                plugin: "vim".into(),
                ..empty()
            },
        })
    })
    .unwrap();
    let wide = tui.frame(100, 22).unwrap();
    assert!(wide.lines.iter().any(|line| line.contains("other")));
    let narrow = tui.frame(99, 22).unwrap();
    assert!(narrow.lines.iter().all(|line| !line.contains("other")));
    assert_eq!(it.api(read_current).unwrap().window, modal);
}

#[test]
fn named_bdelete_from_a_third_window_closes_both_old_file_tiles() {
    let (it, mut tui) = Windows::with_tui("bdelete-shown");
    let old = it.view(it.first).over;
    let second = it.split();
    common::completed(&it.host, &mut tui, ":vsplit b<CR>");
    let kept = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":bd a<CR>");
    assert_eq!(it.api(read_current).unwrap().window, kept);
    assert_eq!(it.editor.text(), "other\n");
    assert!(it.api(|c| c.inspect(it.first)).is_err());
    assert!(it.api(|c| c.inspect(second)).is_err());
    assert!(ops::info(&it.host.own(), old).is_err());
}

#[test]
fn bdelete_preflights_a_parked_vim_binding_before_closing_any_tile() {
    let (it, mut tui) = Windows::with_tui("bdelete-parked");
    let old = it.view(it.first).over;
    let parked = it.split();
    it.api(|c| {
        c.show(windows::Show {
            window: parked,
            ask: open::Ask { plugin: "cli".into(), ..empty() },
        })
    })
    .unwrap();
    it.focus(it.first);
    common::completed(&it.host, &mut tui, ":vsplit b<CR>");
    let kept = it.api(read_current).unwrap().window;
    let cli = it.api(|c| c.inspect(parked)).unwrap().view;
    common::completed(&it.host, &mut tui, ":bd! 0<CR>");
    assert_eq!(it.editor.message(), "E516: No buffers were deleted: bd! 0");
    assert_eq!(it.api(read_current).unwrap().window, kept);
    assert_eq!(it.view(it.first).over, old);
    assert_eq!(it.api(|c| c.inspect(parked)).unwrap().view, cli);
    assert_eq!(
        ops::bytes(&it.host.own(), old).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn structural_keys_refuse_tools_and_file_commands_preserve_docks() {
    let (it, mut tui) = Windows::with_tui("place-commands");
    let peer = it.split();
    let side = place(&it, "side", 1).unwrap();
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let bottom = it.api(read_current).unwrap().window;
    for keys in [
        "<C-w>v",
        "<C-w>=",
        "<C-w>|",
        ":only<CR>",
        "<Space>wm",
        "H",
        "J",
        "K",
        "L",
        "o",
    ] {
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(
            it.editor.message(),
            "Not available in a tool window",
            "{keys}"
        );
        assert_eq!(it.api(read_current).unwrap().window, bottom);
        assert!(it.api(|c| c.inspect(peer)).is_ok());
    }
    common::completed(&it.host, &mut tui, "<Esc>");
    it.focus(it.first);
    for keys in ["<C-w>=", "<Space>wm", "HJKL", "o<Esc>"] {
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.api(|c| c.inspect(side)).unwrap().place, "side");
        assert_eq!(it.api(|c| c.inspect(bottom)).unwrap().place, "bottom");
    }
    assert!(it.api(|c| c.inspect(peer)).is_err());
    for (tool, keys) in [(bottom, "<C-w>c"), (side, "<C-w>q")] {
        it.focus(tool);
        common::completed(&it.host, &mut tui, keys);
        assert!(it.api(|c| c.inspect(tool)).is_err(), "{keys}");
    }
}

#[test]
fn schemes_paint_the_panel_body_and_its_title_in_each_listing() {
    let (it, mut tui) = Windows::with_tui("place-theme");
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    common::completed(&it.host, &mut tui, ":e b<CR>:set nu<CR>:set nonu<CR>");
    for command in [":ls", ":jumps", ":options", ":messages"] {
        common::completed(&it.host, &mut tui, &format!("{command}<CR>"));
        let frame = tui.frame(100, 30).unwrap();
        let title = frame
            .lines
            .iter()
            .position(|row| row.trim() == command)
            .unwrap_or_else(|| panic!("{command}: {:?}", frame.lines));
        let bg = look::bg(look::rgb(16, 17, 22));
        assert!(frame.runs[title].iter().any(|r| {
            r.from == 0
                && r.style & look::BOLD != 0
                && r.style & look::bg(u32::MAX) == bg
        }));
        common::completed(&it.host, &mut tui, "q");
    }
    common::completed(&it.host, &mut tui, ":colorscheme alternate<CR>:ls<CR>");
    let frame = tui.frame(100, 30).unwrap();
    let row = frame.lines.iter().position(|row| row.trim() == ":ls").unwrap();
    let panel = look::bg(look::rgb(14, 18, 27));
    assert!(
        frame.runs[row + 1]
            .iter()
            .any(|r| { r.from == 0 && r.style & look::bg(u32::MAX) == panel })
    );
}

#[test]
fn output_has_option_feedback_completion_preview_and_reset() {
    let (it, mut tui) = Windows::with_tui("output-option");
    common::completed(&it.host, &mut tui, ":set output=f<Tab><CR>");
    assert_eq!(it.editor.message(), "output: float");
    common::completed(&it.host, &mut tui, ":options<CR>");
    let output = it.api(read_current).unwrap().window;
    assert_eq!(it.api(|c| c.inspect(output)).unwrap().place, "float");
    assert!(it.editor.text().lines().any(|row| row == "output: float"));
    common::completed(&it.host, &mut tui, ":set output=bottom<CR>q");
    common::completed(&it.host, &mut tui, ":set output?<CR>");
    assert_eq!(it.editor.message(), "output: float");
    common::completed(&it.host, &mut tui, ":set output&<CR>");
    assert_eq!(it.editor.message(), "output: bottom");
    common::completed(&it.host, &mut tui, ":set output=invalid<CR>");
    assert_eq!(it.editor.message(), "E474: Invalid argument: output=invalid");
}

#[test]
fn returning_from_bottom_keeps_later_origin_motion_and_scroll() {
    let (it, mut tui) = Windows::with_tui("place-origin-moved");
    super::long_file(&it);
    common::completed(&it.host, &mut tui, ":e long<CR>:ls<CR>");
    let output = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<C-w>k70Gzt");
    let changed = it.view(it.first);
    it.focus(output);
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    let restored = it.view(it.first);
    assert_eq!((restored.top, restored.cursor), (changed.top, changed.cursor));
}

#[test]
fn deleting_a_listing_preserves_the_unsaved_file_in_its_tab() {
    for (place, listing, setup) in [
        ("bottom", "ls", ""),
        ("float", "ls", ":tabnew a<CR>"),
        ("float", "options", ":vsplit<CR>"),
        ("bottom", "options", ":tabnew a<CR>:vsplit<CR>"),
    ] {
        let (it, mut tui) = Windows::with_tui("bdelete-listing");
        let keys = format!("{setup}:set output={place}<CR>iX<Esc>");
        common::completed(&it.host, &mut tui, &keys);
        let origin = it.api(read_current).unwrap();
        common::completed(&it.host, &mut tui, &format!(":{listing}<CR>"));
        let tool = it.api(read_current).unwrap().window;
        assert_ne!(tool, origin.window);
        common::completed(&it.host, &mut tui, ":bd<CR>");
        let focus = it.api(read_current).unwrap();
        assert_eq!((focus.tab, focus.window), (origin.tab, origin.window));
        assert!(it.api(|c| c.inspect(tool)).is_err());
        assert_eq!(it.editor.text(), "Xalpha\nbeta\ngamma\ndelta\n");
        common::completed(&it.host, &mut tui, ":bd<CR>");
        assert!(it.editor.message().starts_with("E89:"));
    }
}

#[test]
fn buffer_changes_from_a_listing_land_in_its_file_tile() {
    for (place, command, orphaned) in [
        ("bottom", ":e b<CR>", false),
        ("float", ":e b<CR>", true),
        ("bottom", ":b 1<CR>", true),
        ("float", ":b 1<CR>", false),
        ("bottom", ":e missing<CR>", false),
        ("bottom", "<C-o>", false),
    ] {
        let (it, mut tui) = Windows::with_tui("file-from-listing");
        let keys =
            format!(":e b<CR>:e a<CR>:vsplit<CR>:set output={place}<CR>");
        common::completed(&it.host, &mut tui, &keys);
        let origin = it.api(read_current).unwrap().window;
        common::completed(&it.host, &mut tui, ":ls<CR>");
        let tool = it.api(read_current).unwrap().window;
        let listing = it.view(tool).over;
        if orphaned {
            it.api(|c| c.close(origin)).unwrap();
        }
        common::completed(&it.host, &mut tui, command);
        let target = if orphaned { it.first } else { origin };
        assert_eq!(it.api(read_current).unwrap().window, target, "{command}");
        let text = if command.contains("missing") { "" } else { "other\n" };
        assert_eq!(it.editor.text(), text);
        if place == "float" {
            assert!(it.api(|c| c.inspect(tool)).is_err());
            continue;
        }
        let info = it.api(|c| c.inspect(tool)).unwrap();
        assert_eq!((info.over, info.title.as_str()), (listing, ":ls"));
        it.focus(tool);
        common::completed(&it.host, &mut tui, "q");
        assert_eq!(it.api(read_current).unwrap().window, target);
    }
}

#[test]
fn showing_a_file_from_the_side_uses_the_tools_origin() {
    let (it, _tui) = Windows::with_tui("show-from-side");
    let side = place(&it, "side", 2).unwrap();
    let tool = it.view(side).over;
    it.api(|c| {
        c.show(windows::Show {
            window: side,
            ask: open::Ask { target: it.source("b"), ..empty() },
        })
    })
    .unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "other\n");
    let info = it.api(|c| c.inspect(side)).unwrap();
    assert_eq!((info.over, info.title.as_str()), (tool, "side"));
    it.focus(side);
    it.api(|c| c.show(windows::Show { window: side, ask: empty() })).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "");
    assert_eq!(it.view(side).over, tool);
}

#[test]
fn shrinking_away_a_side_tool_preserves_a_pending_command() {
    let (it, mut tui) = Windows::with_tui("side-command");
    let side = it
        .api(|c| {
            c.place(windows::Place {
                origin: it.first,
                ask: open::Ask {
                    target: it.source("b"),
                    name: "side".into(),
                    plugin: "vim".into(),
                    ..empty()
                },
                place: "side".into(),
                content_lines: 2,
                retain: false,
            })
        })
        .unwrap();
    it.focus(it.first);
    tui.frame(100, 30).unwrap();
    common::completed(&it.host, &mut tui, ":set");
    let frame = tui.frame(59, 20).unwrap();
    assert!(frame.lines.iter().all(|line| line.trim() != "side"));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, " nu<CR>");
    assert!(super::options(&it, it.first).number);
    assert!(it.api(|c| c.inspect(side)).is_err());
    let frame = tui.frame(59, 20).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("alpha")));
    let before = ops::bytes(&it.host.own(), it.view(it.first).over).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, "x");
    let after = ops::bytes(&it.host.own(), it.view(it.first).over).unwrap();
    assert_ne!(after, before);
    assert!(it.editor.text().starts_with("lpha"));
}

#[test]
fn swapping_a_file_toward_a_tool_explains_the_refusal() {
    let (it, mut tui) = Windows::with_tui("swap-toward-tool");
    common::completed(&it.host, &mut tui, ":ls<CR><C-w>k<Space>wmJ");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.message(), "Not available in a tool window");
}

#[test]
fn opening_a_file_dismisses_a_side_tool_displayed_as_a_float() {
    let (it, mut tui) = Windows::with_tui("open-from-modal-side");
    let side = place(&it, "side", 2).unwrap();
    let frame = tui.frame(59, 20).unwrap();
    assert_eq!(frame.lines[0].trim_end(), "side");
    it.api(|c| {
        c.show(windows::Show {
            window: side,
            ask: open::Ask { target: it.source("b"), ..empty() },
        })
    })
    .unwrap();
    assert!(it.api(|c| c.inspect(side)).is_err());
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn closing_the_side_on_resize_keeps_a_write_in_its_file() {
    let (it, mut tui) = Windows::with_tui("side-write");
    let source = super::SaveSource::new(b"before\n");
    it.rig.load("controlled", source.booted()).unwrap();
    let target = reovim_sdk::cell::resolve(
        &it.host.own(),
        reovim_sdk::walk::ROOT,
        "/module/controlled/file",
    )
    .unwrap();
    it.api(|c| {
        c.show(windows::Show {
            window: it.first,
            ask: open::Ask { target, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    let side = place(&it, "side", 1).unwrap();
    it.focus(it.first);
    tui.frame(100, 30).unwrap();
    reovim_rig::typed(&mut tui, "ix<Esc>:w<CR>");
    assert!(source.started());
    let frame = tui.frame(59, 20).unwrap();
    assert!(frame.lines.iter().any(|line| line.contains("xbefore")));
    assert!(it.api(|c| c.inspect(side)).is_err());
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    source.complete(Ok(()));
    common::settled(&it.host, &mut tui);
    assert_eq!(source.bytes(), b"xbefore\n");
    tui.frame(59, 20).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
}

#[test]
fn redirected_changes_preserve_a_modified_unnamed_origin() {
    let routes = [
        ":e b<CR>", ":b 1<CR>", ":bn<CR>", ":bp<CR>", "<C-o>", "<C-^>",
        ":e #<CR>", "<CR>",
    ];
    for keys in routes {
        let (it, mut tui) = Windows::with_tui("redirect-unsaved");
        common::completed(&it.host, &mut tui, ":e b<CR>");
        it.api(|c| c.show(windows::Show { window: it.first, ask: empty() }))
            .unwrap();
        common::completed(&it.host, &mut tui, "iKEEP<Esc>");
        let draft = it.view(it.first).over;
        let listing = if keys == "<CR>" { ":jumps<CR>" } else { ":ls<CR>" };
        common::completed(&it.host, &mut tui, listing);
        let tool = it.api(read_current).unwrap().window;
        assert_ne!(tool, it.first);
        common::completed(&it.host, &mut tui, keys);
        let frame = tui.frame(100, 30).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, tool, "{keys}");
        assert_eq!(it.view(it.first).over, draft, "{keys}");
        assert!(frame.lines.last().unwrap().contains("E37:"), "{keys}");
        assert_eq!(ops::bytes(&it.host.own(), draft).unwrap(), b"KEEP");
    }
}

#[test]
fn only_forced_edit_replaces_an_unnamed_origin() {
    for keys in [":e! b<CR>", ":e! #<CR>"] {
        let (it, mut tui) = Windows::with_tui("redirect-forced");
        common::completed(&it.host, &mut tui, ":e b<CR>");
        it.api(|c| c.show(windows::Show { window: it.first, ask: empty() }))
            .unwrap();
        common::completed(&it.host, &mut tui, "iKEEP<Esc>:ls<CR>");
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{keys}");
        assert_eq!(it.editor.text(), "other\n", "{keys}");
    }
}

fn assert_modified(it: &Windows, draft: Rd, text: &[u8]) {
    let ctx = it.host.own();
    assert_eq!(ops::bytes(&ctx, draft).unwrap(), text);
    assert!(reovim_client_region::bufferlist::modified(&ctx, draft).unwrap());
}

fn quit_after_exploring(command: &str) {
    let (it, mut tui) = Windows::with_tui(&format!("explorer-{command}"));
    it.rig.file("dir/note", b"opened from explorer\n");
    common::completed(&it.host, &mut tui, ":explore dir<CR>");
    let listing = it.view(it.api(read_current).unwrap().window).over;
    common::completed(&it.host, &mut tui, "G<CR>");
    assert_eq!(it.editor.text(), "opened from explorer\n");
    let ctx = it.host.own();
    assert!(
        !reovim_client_region::bufferlist::modified(&ctx, listing).unwrap()
    );
    let keys = format!(":{command}<CR>");
    let step = common::completed(&it.host, &mut tui, &keys);
    assert_eq!(step, reovim_client_tui::Step::Quit(0));
}

#[test]
fn quit_after_explorer_opens_a_file() {
    quit_after_exploring("q");
}

#[test]
fn quit_all_after_explorer_opens_a_file() {
    quit_after_exploring("qa");
}

#[test]
fn quit_all_recovers_a_previously_shown_unnamed_draft() {
    let (it, mut tui) = Windows::with_tui("quit-hidden-unnamed");
    common::completed(&it.host, &mut tui, ":new<CR>iKEEP<Esc>");
    let window = it.api(read_current).unwrap().window;
    let draft = it.view(window).over;
    it.api(|c| c.close(window)).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    let step = common::completed(&it.host, &mut tui, ":qa<CR>");
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    let status = reovim_rig::status(&mut tui);
    assert_eq!(it.view(it.first).over, draft, "{status}");
    assert!(status.contains("E37:"), "{status}");
    assert_modified(&it, draft, b"KEEP");
}

#[test]
fn buffer_switches_preserve_the_modified_unnamed_draft() {
    for listing in ["", ":ls<CR>"] {
        let (it, mut tui) = Windows::with_tui("switch-unsaved");
        common::completed(&it.host, &mut tui, ":e b<CR>");
        it.api(|c| c.show(windows::Show { window: it.first, ask: empty() }))
            .unwrap();
        common::completed(&it.host, &mut tui, "iKEEP<Esc>");
        let draft = it.view(it.first).over;
        common::completed(&it.host, &mut tui, listing);
        let window = it.api(read_current).unwrap().window;
        for (keys, error) in [
            (":b! 1<CR>", "E37:"),
            (":bn!<CR>", "E477:"),
            (":bp!<CR>", "E477:"),
            ("<C-^>", "E37:"),
        ] {
            common::completed(&it.host, &mut tui, keys);
            assert!(reovim_rig::status(&mut tui).contains(error), "{keys}");
            assert_eq!(it.api(read_current).unwrap().window, window, "{keys}");
            assert_eq!(it.view(it.first).over, draft, "{keys}");
            assert_modified(&it, draft, b"KEEP");
        }
    }
}

#[test]
fn quit_all_finds_the_modified_unnamed_draft_in_another_window() {
    for (new, leave, quit) in [
        (":new", "<C-w>j", ":qa<CR>"),
        (":new", "<C-w>j", ":wqa<CR>"),
        (":tabnew", ":tabprevious<CR>", ":qa<CR>"),
    ] {
        let (it, mut tui) = Windows::with_tui("quit-all-unnamed");
        let keys = format!("{new}<CR>iNONAME<Esc>");
        common::completed(&it.host, &mut tui, &keys);
        let window = it.api(read_current).unwrap().window;
        let draft = it.view(window).over;
        common::completed(&it.host, &mut tui, leave);
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        let step = common::completed(&it.host, &mut tui, quit);
        assert!(!matches!(step, reovim_client_tui::Step::Quit(_)), "{quit}");
        assert!(reovim_rig::status(&mut tui).contains("E37:"));
        assert_eq!(it.api(read_current).unwrap().window, window);
        assert_modified(&it, draft, b"NONAME");
    }
}

fn quit_all_from_listing(place: &str, hide_named: bool) {
    let name = format!("quit-all-{place}-{hide_named}");
    let (it, mut tui) = Windows::with_tui(&name);
    common::completed(&it.host, &mut tui, "iX<Esc>");
    let named = it.view(it.first).over;
    if hide_named {
        common::completed(&it.host, &mut tui, ":e b<CR>");
    }
    let keys = format!(":new<CR>iNONAME<Esc>:set output={place}<CR>");
    common::completed(&it.host, &mut tui, &keys);
    let origin = it.api(read_current).unwrap().window;
    let unnamed = it.view(origin).over;
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    let step = common::completed(&it.host, &mut tui, ":qa<CR>");
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    let message = reovim_rig::status(&mut tui);
    assert!(message.contains("E162:"), "{message}");
    let focus = if hide_named { tool } else { it.first };
    assert_eq!(it.api(read_current).unwrap().window, focus);
    assert_eq!(it.view(origin).over, unnamed);
    assert_modified(&it, unnamed, b"NONAME");
    assert_modified(&it, named, b"Xalpha\nbeta\ngamma\ndelta\n");
}

#[test]
fn quit_all_from_bottom_preserves_both_modified_drafts() {
    quit_all_from_listing("bottom", false);
}

#[test]
fn quit_all_from_float_preserves_both_modified_drafts() {
    quit_all_from_listing("float", false);
}

#[test]
fn quit_all_keeps_the_listing_when_the_hidden_draft_cannot_be_shown() {
    quit_all_from_listing("bottom", true);
}

#[test]
fn write_quit_in_a_listing_preserves_the_modified_file() {
    for keys in ["ZZ", ":x<CR>", ":wq<CR>"] {
        let (it, mut tui) = Windows::with_tui("write-quit-listing");
        common::completed(&it.host, &mut tui, "iX<Esc>:ls<CR>");
        let tool = it.api(read_current).unwrap().window;
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{keys}");
        assert!(it.api(|c| c.inspect(tool)).is_err());
        assert_eq!(it.editor.text(), "Xalpha\nbeta\ngamma\ndelta\n");
        assert_eq!(
            std::fs::read(it.rig.dir().join("a")).unwrap(),
            b"alpha\nbeta\ngamma\ndelta\n"
        );
        common::completed(&it.host, &mut tui, ":q<CR>");
        assert!(it.editor.message().starts_with("E37:"));
    }
}

#[test]
fn unsupported_key_command_reports_the_error_on_the_row() {
    let (it, mut tui) = Windows::with_tui("unsupported-key");
    common::completed(&it.host, &mut tui, ":ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    let draft = it.view(tool).over;
    it.focus(it.first);
    it.api(|c| {
        c.show(windows::Show {
            window: it.first,
            ask: open::Ask { target: draft, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    common::completed(&it.host, &mut tui, ":x<CR>");
    let diagnostic = it.editor.message();
    assert_eq!(diagnostic, "E212: Can't open file for writing: Unsupported");
    common::completed(&it.host, &mut tui, "ZZ");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.message(), diagnostic);
    common::completed(&it.host, &mut tui, ":e b<CR>");
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn switching_tabs_restores_a_focused_side_as_a_modal() {
    let (it, mut tui) = Windows::with_tui("side-tab");
    let side = place(&it, "side", 2).unwrap();
    tui.frame(100, 30).unwrap();
    it.tabs(|c| c.create(empty())).unwrap();
    tui.frame(59, 20).unwrap();
    common::completed(&it.host, &mut tui, ":tabprevious<CR>");
    let frame = tui.frame(59, 20).unwrap();
    assert_eq!(frame.lines[0].trim_end(), "side");
    assert_eq!(it.api(read_current).unwrap().window, side);
}

#[test]
fn orphaned_float_checks_the_surviving_file_tile() {
    let (it, mut tui) = Windows::with_tui("orphaned-modified");
    it.api(|c| c.show(windows::Show { window: it.first, ask: empty() }))
        .unwrap();
    common::completed(&it.host, &mut tui, "iKEEP<Esc>:vsplit b<CR>");
    let origin = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":set output=float<CR>:ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    it.api(|c| c.close(origin)).unwrap();
    common::completed(&it.host, &mut tui, ":e a<CR>");
    assert_eq!(it.api(read_current).unwrap().window, tool);
    assert!(reovim_rig::status(&mut tui).contains("E37:"));
    common::completed(&it.host, &mut tui, "q");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "KEEP");
}

#[test]
fn opening_a_directory_from_output_keeps_the_modified_destination() {
    let (it, mut tui) = Windows::with_tui("tool-container");
    common::completed(&it.host, &mut tui, "iKEEP<Esc>:ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":explore dir<CR>");
    let listing = it.api(read_current).unwrap().window;
    assert_ne!(listing, tool);
    assert_eq!(it.api(|c| c.inspect(listing)).unwrap().title, "dir");
    common::completed(&it.host, &mut tui, "<Space>e");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.editor.text().starts_with("KEEPalpha"));
}

#[test]
fn shrinking_preserves_the_files_pending_input() {
    for (name, pending, finish, text) in [
        ("operator", "d", "d", "beta"),
        ("count", "2", "x", "pha"),
        ("register", "\"a", "x", "lpha"),
        ("insert", "i", "KEEP<Esc>", "KEEPalpha"),
    ] {
        let (it, mut tui) = Windows::with_tui(&format!("modal-{name}"));
        let side = place(&it, "side", 1).unwrap();
        it.focus(it.first);
        tui.frame(100, 30).unwrap();
        common::completed(&it.host, &mut tui, pending);
        tui.frame(59, 20).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{name}");
        common::completed(&it.host, &mut tui, finish);
        assert!(it.editor.text().starts_with(text), "{name}");
        tui.frame(59, 20).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        assert!(it.api(|c| c.inspect(side)).is_err());
    }
}

#[test]
fn directory_opens_beside_the_current_file() {
    for command in [":e dir", ":explore dir"] {
        let (it, mut tui) = Windows::with_tui("directory-side");
        it.rig.file("dir/note", b"from the directory\n");
        let before = it.view(it.first);
        common::completed(&it.host, &mut tui, &format!("{command}<CR>"));
        let tool = it.api(read_current).unwrap().window;
        let info = it.api(|call| call.inspect(tool)).unwrap();
        assert_eq!(info.place, "side", "{command}");
        assert_eq!(info.title, "dir");
        assert_eq!(it.view(it.first).over, before.over);
        common::completed(&it.host, &mut tui, "G<CR>");
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        assert_eq!(it.editor.text(), "from the directory\n");
        assert_eq!(it.api(|c| c.inspect(tool)).unwrap().title, "dir");
    }
}

#[test]
fn directory_option_completes_validates_and_resets() {
    let (it, mut tui) = Windows::with_tui("directory-option");
    for (keys, message) in [
        ("explorer?", "explorer: side"),
        ("explorer=f<Tab>", "explorer: float"),
        ("explorer=window", "explorer: window"),
        ("explorer=bad", "E474: Invalid argument: explorer=bad"),
        ("explorer&", "explorer: side"),
    ] {
        common::completed(&it.host, &mut tui, &format!(":set {keys}<CR>"));
        assert_eq!(it.editor.message(), message);
    }
}

#[test]
fn shrinking_preserves_bound_keys_and_recording() {
    for (prefix, finish) in [
        ("[", "x"),
        ("]", "x"),
        ("<Space>", "x"),
        (",", "x"),
        ("d", "x"),
        ("qa", "q"),
    ] {
        let (it, mut tui) = Windows::with_tui("modal-held-key");
        let side = place(&it, "side", 1).unwrap();
        it.focus(it.first);
        tui.frame(100, 30).unwrap();
        let spelling = if prefix == "<Space>" { "<lt>Leader>" } else { prefix };
        if prefix != "qa" {
            let keys = format!(r#":bind {spelling}x "set number"<CR>"#);
            common::completed(&it.host, &mut tui, &keys);
        }
        common::completed(&it.host, &mut tui, prefix);
        tui.frame(59, 20).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{prefix}");
        common::completed(&it.host, &mut tui, finish);
        if prefix != "qa" {
            assert!(super::options(&it, it.first).number, "{prefix}");
        }
        tui.frame(59, 20).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{prefix}");
        assert!(it.api(|c| c.inspect(side)).is_err(), "{prefix}");
    }
}

#[test]
fn an_orphaned_tools_destination_belongs_to_its_own_tab() {
    let (it, mut tui) = Windows::with_tui("destination-tab");
    common::completed(&it.host, &mut tui, ":vsplit b<CR>");
    let origin = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":set output=float<CR>:ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    it.api(|c| c.close(origin)).unwrap();
    common::completed(&it.host, &mut tui, ":tabnew<CR>");
    let current = it.api(read_current).unwrap();
    assert_ne!(it.api(|c| c.inspect(tool)).unwrap().tab, current.tab);
    assert_eq!(it.api(|c| c.destination(tool)).unwrap(), it.first);
    assert_eq!(it.api(read_current).unwrap(), current);
}

#[test]
fn a_vim_tool_cannot_replace_another_plugins_destination() {
    let (it, mut tui) = Windows::with_tui("destination-other");
    it.tabs(|c| c.create(open::Ask { plugin: "other".into(), ..empty() }))
        .unwrap();
    let origin = it.api(read_current).unwrap().window;
    let tool = it
        .api(|c| {
            c.place(windows::Place {
                origin,
                ask: open::Ask {
                    target: it.source("b"),
                    name: "side".into(),
                    plugin: "vim".into(),
                    ..empty()
                },
                place: "side".into(),
                content_lines: 1,
                retain: false,
            })
        })
        .unwrap();
    common::completed(&it.host, &mut tui, ":e a<CR>");
    assert_eq!(it.api(read_current).unwrap().window, tool);
    assert_eq!(it.editor.text(), "other\n");
    assert_eq!(it.editor.message(), "edit a: Unsupported");

    it.rig.file("proof", b"");
    it.rig.file("commands", b"set ic\nedit a\ncat b | put proof\n");
    common::completed(&it.host, &mut tui, ":source commands<CR>");
    assert!(it.editor.message().contains("edit a: Unsupported"));
    assert_eq!(it.rig.disk("proof"), b"other\n");
}

#[test]
fn showing_the_explorers_draft_does_not_claim_it() {
    let (it, mut tui) = Windows::with_tui("show-explorer-draft");
    it.rig.file("dir/note", b"opened from explorer\n");
    common::completed(&it.host, &mut tui, ":explore dir<CR>");
    let listing = it.view(it.api(read_current).unwrap().window).over;
    common::completed(&it.host, &mut tui, "G<CR>");
    it.api(|c| {
        c.show(windows::Show {
            window: it.first,
            ask: open::Ask { target: listing, plugin: "vim".into(), ..empty() },
        })
    })
    .unwrap();
    assert_eq!(it.view(it.first).over, listing);
    common::completed(&it.host, &mut tui, ":e b<CR>");
    assert_eq!(it.editor.text(), "other\n");
    assert_eq!(
        common::completed(&it.host, &mut tui, ":qa<CR>"),
        reovim_client_tui::Step::Quit(0)
    );
}

#[test]
fn quitting_a_directory_listing_keeps_the_other_windows_modified_draft() {
    let (it, mut tui) = Windows::with_tui("guard-explorer-quit");
    it.rig.file("dir/note", b"note\n");
    common::completed(&it.host, &mut tui, ":new<CR>iNONAME<Esc>");
    let draft = it.view(it.api(read_current).unwrap().window).over;
    common::completed(&it.host, &mut tui, "<C-w>j");
    for command in [":e .<CR>", ":e dir<CR>", ":explore<CR>"] {
        common::completed(&it.host, &mut tui, command);
        let listing = it.api(read_current).unwrap().window;
        assert_eq!(it.api(|c| c.inspect(listing)).unwrap().place, "side");
        let step = common::completed(&it.host, &mut tui, ":q<CR>");
        assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
        assert!(it.api(|c| c.inspect(listing)).is_err());
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        assert_modified(&it, draft, b"NONAME");
    }
    assert_eq!(
        common::completed(&it.host, &mut tui, ":qa!<CR>"),
        reovim_client_tui::Step::Quit(0)
    );
}

fn edit_after_write_to_loaded(
    case: &str,
    target: &str,
) -> (Windows, reovim_client_tui::Tui, Rd) {
    let (it, mut tui) = Windows::with_tui(case);
    if target == "b" {
        reovim_client_region::drafted(&it.host.own(), Some(it.source("b")))
            .unwrap();
    }
    common::completed(&it.host, &mut tui, ":new<CR>iN<Esc>");
    let draft = it.view(it.api(read_current).unwrap().window).over;
    let original = it.rig.disk(target);
    common::completed(&it.host, &mut tui, &format!(":w {target}<CR>"));
    assert!(reovim_rig::status(&mut tui).contains("E139:"));
    assert_eq!(it.rig.disk(target), original);
    common::completed(&it.host, &mut tui, "oMORE<Esc>");
    (it, tui, draft)
}

fn quit_after_write_to_loaded(case: &str, target: &str, leave: &str) {
    let (it, mut tui, draft) = edit_after_write_to_loaded(case, target);
    common::completed(&it.host, &mut tui, leave);
    let step = common::completed(&it.host, &mut tui, ":qa<CR>");
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    assert!(reovim_rig::status(&mut tui).contains("E37:"));
    assert_eq!(it.view(it.api(read_current).unwrap().window).over, draft);
    assert_modified(&it, draft, b"N\nMORE\n");
}

#[test]
fn write_onto_loaded_file_guards_quit_from_another_window() {
    quit_after_write_to_loaded("loaded-visible", "a", "<C-w>j");
}

#[test]
fn write_onto_loaded_file_guards_quit_after_close() {
    quit_after_write_to_loaded("loaded-closed", "a", ":close<CR>");
}

#[test]
fn write_onto_loaded_hidden_file_guards_quit() {
    quit_after_write_to_loaded("loaded-hidden", "b", "<C-w>j");
}

#[test]
fn write_onto_loaded_file_guards_explorer_quit() {
    let (it, mut tui, draft) = edit_after_write_to_loaded("loaded-door", "a");
    common::completed(&it.host, &mut tui, "<C-w>j:explore<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|row| row.starts_with("../")));
    let listing = it.api(read_current).unwrap().window;
    let step = common::completed(&it.host, &mut tui, ":q<CR>");
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    assert!(it.api(|c| c.inspect(listing)).is_err());
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_modified(&it, draft, b"N\nMORE\n");
}

#[test]
fn cli_checks_only_the_destination_draft() {
    let (it, mut tui) = Windows::with_tui("cli-guard");
    common::completed(&it.host, &mut tui, "iEDIT<Esc>:cli<CR>");
    assert!(reovim_rig::status(&mut tui).contains("E37:"));
    common::completed(&it.host, &mut tui, "u");
    common::completed(&it.host, &mut tui, ":new<CR>iN<Esc>:cli<CR>");
    assert!(reovim_rig::status(&mut tui).contains("E37:"));
    let draft = it.view(it.api(read_current).unwrap().window).over;
    common::completed(&it.host, &mut tui, "<C-w>j:cli<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.iter().any(|line| line.trim_end().ends_with(" >")));
    assert_modified(&it, draft, b"N");
}

#[test]
fn explorer_toggles_focus_and_closes_back_to_its_file() {
    let (it, mut tui) = Windows::with_tui("explorer-toggle");
    it.rig.file("dir/note", b"file\n");
    common::completed(&it.host, &mut tui, ":e dir/note<CR><Space>e");
    let tool = it.api(read_current).unwrap().window;
    assert_eq!(it.api(|c| c.inspect(tool)).unwrap().title, "dir");
    common::completed(&it.host, &mut tui, "<C-w>l<Space>e");
    assert_eq!(it.api(read_current).unwrap().window, tool);
    common::completed(&it.host, &mut tui, "<Space>e");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), "file\n");
    assert!(it.api(|c| c.inspect(tool)).is_err());
}

#[test]
fn explorer_reuses_its_window_for_directories_and_creation() {
    let (it, mut tui) = Windows::with_tui("explorer-relist");
    std::fs::create_dir(it.rig.dir().join("dir/sub")).unwrap();
    it.rig.file("dir/sub/note", b"child\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>j<CR>");
    let tool = it.api(read_current).unwrap().window;
    assert_eq!(it.api(|c| c.inspect(tool)).unwrap().title, "sub");
    assert!(it.editor.text().contains("note\n"));
    common::completed(&it.host, &mut tui, "-");
    assert_eq!(it.api(read_current).unwrap().window, tool);
    assert_eq!(
        it.api(|c| c.inspect(tool)).unwrap().title,
        "dir",
        "{}",
        it.editor.message()
    );
    common::completed(&it.host, &mut tui, "anew.md<CR>");
    assert!(it.rig.dir().join("dir/new.md").exists());
    assert!(it.editor.text().contains("new.md\n"));
}

#[test]
fn explorer_copies_one_path_and_a_visual_range() {
    let (it, mut tui) = Windows::with_tui("explorer-paths");
    it.editor.set_home_directory(Some("/dir".into()));
    std::fs::create_dir(it.rig.dir().join("dir/a")).unwrap();
    it.rig.file("dir/a/note", b"child\n");
    it.rig.file("dir/b", b"bee\n");
    common::completed(&it.host, &mut tui, ":e dir<CR>j<Space>y");
    assert_eq!(common::cat(&it.host, "registers/\""), "~/a/");
    common::completed(&it.host, &mut tui, "Vj<Space>y");
    assert_eq!(common::cat(&it.host, "registers/\""), "~/a/\n~/b");
}

#[test]
fn explorer_uses_the_listing_as_its_ex_context() {
    for quit in [":q<CR>", ":q!<CR>"] {
        let (it, mut tui) = Windows::with_tui("explorer-ex");
        common::completed(&it.host, &mut tui, "iKEEP<Esc>:e dir<CR>");
        let listing = it.api(read_current).unwrap().window;
        common::completed(&it.host, &mut tui, ":set number<CR>");
        assert!(super::options(&it, listing).number);
        assert!(!super::options(&it, it.first).number);
        common::completed(&it.host, &mut tui, ":w<CR>");
        assert!(it.editor.message().contains("E21"), "{}", it.editor.message());
        assert_eq!(it.rig.disk("a"), b"alpha\nbeta\ngamma\ndelta\n");
        common::completed(&it.host, &mut tui, quit);
        assert_eq!(
            it.api(read_current).unwrap().window,
            it.first,
            "{quit} {}",
            it.editor.message()
        );
        assert!(it.editor.text().starts_with("KEEPalpha"));
    }
}

#[test]
fn explorer_float_and_narrow_side_close_on_file_selection() {
    for (place, cols) in [("float", 100), ("side", 59)] {
        let (it, mut tui) = Windows::with_tui("explorer-modal");
        it.rig.file("dir/note", b"selected\n");
        tui.frame(cols, 24).unwrap();
        let keys = format!(":set explorer={place}<CR>:e dir<CR>");
        common::completed(&it.host, &mut tui, &keys);
        let tool = it.api(read_current).unwrap().window;
        assert_eq!(it.api(|c| c.inspect(tool)).unwrap().place, place);
        common::completed(&it.host, &mut tui, "G<CR>");
        assert!(it.api(|c| c.inspect(tool)).is_err());
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        assert_eq!(it.editor.text(), "selected\n");
    }
}

#[test]
fn explorer_window_replaces_and_restores_the_previous_view() {
    let (it, mut tui) = Windows::with_tui("explorer-window");
    let before = it.view(it.first);
    common::completed(&it.host, &mut tui, ":set explorer=window<CR>:e dir<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_ne!(it.view(it.first).over, before.over);
    assert!(it.editor.text().contains("../"));
    common::completed(&it.host, &mut tui, "<Space>e");
    assert_eq!(it.view(it.first).over, before.over);
    assert!(it.editor.text().starts_with("alpha\n"));
}

#[test]
fn submitted_lines_keep_their_origin_and_precede_later_keys() {
    use reovim_client_api::windows::command_line;
    use reovim_kernel_interface::{Calls, Rights};
    let (it, mut tui) = Windows::with_tui("raw-command-order");
    common::completed(&it.host, &mut tui, ":vsplit<CR>");
    let current = it.api(read_current).unwrap().window;
    let ctx = it.host.own();
    let h = ctx.open(it.manager, Rights::WRITE).unwrap();
    let submit = |window, text: &str| {
        command_line::Call(&mut (&ctx as &dyn Calls), h)
            .submit(command_line::Line { window, text: text.into() })
    };
    assert_eq!(submit(it.first, "3"), Err(Error::Stale));
    submit(current, "2").unwrap();
    assert_eq!(submit(current, "3"), Err(Error::Busy));
    common::completed(&it.host, &mut tui, "x");
    assert_eq!(it.editor.text(), "alpha\neta\ngamma\ndelta\n");
    ops::close(&ctx, h).unwrap();
}

#[test]
fn toggling_a_visible_explorer_remembers_the_requesting_split() {
    let (it, mut tui) = Windows::with_tui("explorer-split-origin");
    common::completed(&it.host, &mut tui, "<Space>e<C-w>l:vsplit b<CR>");
    let split = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<Space>e<Space>e");
    assert_eq!(it.api(read_current).unwrap().window, split);
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn named_tool_labels_follow_focus_in_both_headers() {
    let (it, mut tui) = Windows::with_tui("explorer-header");
    common::completed(&it.host, &mut tui, ":set showtabline=2<CR>:e dir<CR>");
    assert!(tui.frame(80, 23).unwrap().lines[0].contains("dir"));
    let plugin = reovim_plugin_bufferline::boot();
    it.host.load("bufferline", plugin.module, plugin.drivers).unwrap();
    tui.tick().unwrap();
    assert!(tui.frame(80, 23).unwrap().lines[0].contains("*dir"));
    common::completed(&it.host, &mut tui, "<C-w>l");
    let header = tui.frame(80, 23).unwrap().lines[0].clone();
    assert!(header.starts_with("*a"));
    assert!(!header.contains("dir"));
}

#[test]
fn directory_references_open_beside_their_file() {
    for keys in ["gF", "gd"] {
        let (it, mut tui) = Windows::with_tui("explorer-directory-reference");
        it.rig.file("paths.md", b"./dir/\n");
        common::completed(&it.host, &mut tui, ":e paths.md<CR>0");
        common::completed(&it.host, &mut tui, keys);
        let listing = it.api(read_current).unwrap().window;
        assert_eq!(
            it.api(|c| c.inspect(listing)).unwrap().title,
            "dir",
            "{keys}"
        );
        common::completed(&it.host, &mut tui, "<Space>e");
        assert_eq!(it.editor.text(), "./dir/\n");
    }
}

#[test]
fn destination_guards_apply_when_the_explorer_replaces_a_buffer() {
    let (it, mut tui) = Windows::with_tui("explorer-window-guard");
    common::completed(&it.host, &mut tui, ":new<CR>iKEEP<Esc>");
    let file = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":set explorer=window<CR>:e dir<CR>");
    assert!(it.editor.message().contains("E37:"));
    assert_eq!(it.editor.text(), "KEEP");
    it.rig.file("dir/note", b"selected\n");
    common::completed(
        &it.host,
        &mut tui,
        ":set explorer=side<CR>:e dir<CR>G<CR>",
    );
    let listing = it.api(read_current).unwrap().window;
    assert_ne!(listing, file);
    assert!(it.editor.message().contains("E37:"));
    common::completed(&it.host, &mut tui, ":q!<CR>");
    assert_eq!(it.api(read_current).unwrap().window, file);
    assert_eq!(it.editor.text(), "KEEP");
}

#[test]
fn non_filesystem_entries_copy_the_absolute_tree_path() {
    let (it, mut tui) = Windows::with_tui("explorer-tree-copy");
    it.editor.set_home_directory(Some("/module".into()));
    common::completed(&it.host, &mut tui, ":e dir<CR>--gg<Space>y");
    assert_eq!(common::cat(&it.host, "registers/\""), "/module/");
}

fn close_listing(place: &str, cols: u16, keys: &str) {
    let (it, mut tui) =
        Windows::with_tui(&format!("close-{place}-{cols}-{keys}"));
    common::completed(&it.host, &mut tui, ":new<CR>iKEEP<Esc>");
    let dirty = it.view(it.api(read_current).unwrap().window).over;
    common::completed(&it.host, &mut tui, "<C-w>j");
    let file = it.view(it.first).over;
    tui.frame(cols, 24).unwrap();
    let open = format!(":set explorer={place}<CR>:e dir<CR>");
    common::completed(&it.host, &mut tui, &open);
    let window = it.api(read_current).unwrap().window;
    let listing = it.view(window).over;
    assert_ne!(listing, file);
    let step = common::completed(&it.host, &mut tui, keys);
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.view(it.first).over, file);
    assert!(!it.editor.message().contains("unsupported"));
    assert!(ops::info(&it.host.own(), listing).is_err());
    assert_modified(&it, dirty, b"KEEP");
}

macro_rules! listing_commands {
    ($module:ident, $place:literal, $cols:literal) => {
        mod $module {
            use super::close_listing;

            #[test]
            fn delete() {
                close_listing($place, $cols, ":bd<CR>");
            }
            #[test]
            fn force_delete() {
                close_listing($place, $cols, ":bd!<CR>");
            }
            #[test]
            fn close_binding() {
                close_listing($place, $cols, "<Space>bd");
            }
            #[test]
            fn zz() {
                close_listing($place, $cols, "ZZ");
            }
            #[test]
            fn zq() {
                close_listing($place, $cols, "ZQ");
            }
            #[test]
            fn xit() {
                close_listing($place, $cols, ":x<CR>");
            }
            #[test]
            fn write_quit() {
                close_listing($place, $cols, ":wq<CR>");
            }
        }
    };
}

listing_commands!(close_side, "side", 100);
listing_commands!(close_window, "window", 100);
listing_commands!(close_float, "float", 100);
listing_commands!(close_modal, "side", 50);

#[test]
fn narrow_tools_leave_the_command_row_visible() {
    for open in [":e dir<CR>", ":set output=float<CR>:ls<CR>"] {
        let (it, mut tui) = Windows::with_tui("modal-row");
        tui.frame(50, 12).unwrap();
        common::completed(&it.host, &mut tui, open);
        common::completed(&it.host, &mut tui, ":set");
        let frame = tui.frame(50, 12).unwrap();
        assert!(frame.lines.last().unwrap().contains(":set"), "{frame:?}");
        assert_eq!(frame.cursor, (11, 4));
        common::completed(&it.host, &mut tui, "<Esc>");
        if open == ":e dir<CR>" {
            common::completed(&it.host, &mut tui, "anote");
            let frame = tui.frame(50, 12).unwrap();
            assert!(frame.lines.last().unwrap().starts_with("Create: note"));
            assert_eq!(frame.cursor, (11, 12));
        }
    }
}

#[test]
fn narrowing_closes_an_unfocused_side_and_growth_keeps_it_closed() {
    let (it, mut tui) = Windows::with_tui("close-on-shrink");
    tui.frame(100, 24).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let tool = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<C-w>l");
    for cols in [59, 100] {
        tui.frame(cols, 24).unwrap();
        assert_eq!(it.api(read_current).unwrap().window, it.first);
        assert!(it.api(|c| c.inspect(tool)).is_err());
    }
}

#[test]
fn startup_directory_is_visible_while_key_initialization_is_held() {
    let it = Windows::built("startup-listing", false);
    it.rig.file("dir/visible-entry", b"x");
    let ctx = it.host.own();
    let provider = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(provider, Some(it.source("dir")));
    it.editor.hold_init(true);
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    let frame = tui.frame(80, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.starts_with("visible-entry")));
}

#[test]
fn editing_a_file_reuses_the_unfocused_directory_until_it_changes() {
    let (it, mut tui) = Windows::with_tui("retained-directory");
    tui.frame(100, 24).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let tool = it.api(read_current).unwrap().window;
    let draft = it.view(tool).over;
    let reads =
        reovim_rig::looks::counted_draft(&it.host, "listing-reads", draft)
            .unwrap();
    common::completed(&it.host, &mut tui, "<C-w>l");
    let original = tui.frame(100, 24).unwrap();
    let before = reads.get();
    assert!(before > 0);
    common::completed(&it.host, &mut tui, "ihello");
    let frame = tui.frame(100, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.contains("hello")));
    assert_eq!(&original.lines[0][..40], &frame.lines[0][..40]);
    assert_eq!(reads.get(), before, "unchanged side was queried");
    it.api(|c| {
        c.refresh(windows::Refresh {
            window: tool,
            origin: it.first,
            title: "new title\x1b".into(),
            content_lines: 2,
        })
    })
    .unwrap();
    let frame = tui.frame(100, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.starts_with("new title^[")));
    assert!(reads.get() > before);
    let before = reads.get();
    common::completed(&it.host, &mut tui, "<Esc>:colorscheme alternate<CR>");
    let themed = tui.frame(100, 24).unwrap();
    assert_ne!(themed.runs[0], frame.runs[0]);
    assert!(reads.get() > before);
    let before = reads.get();
    let resized = tui.frame(100, 18).unwrap();
    assert!(resized.lines.iter().any(|row| row.starts_with("new title")));
    assert!(reads.get() > before);
}

#[test]
fn static_command_output_can_be_retained_while_unfocused() {
    let (it, mut tui) = Windows::with_tui("retain-output");
    common::completed(&it.host, &mut tui, ":e b<CR>:ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    let info = it.api(|c| c.inspect(tool)).unwrap();
    assert_eq!(info.title, ":ls");
    assert!(info.retain);
}

#[test]
fn retained_bottom_moves_up_with_the_command_row() {
    let (it, mut tui) = Windows::with_tui("moving-bottom");
    it.rig.file("c", b"three\n");
    it.rig.file("long", b"four\n");
    common::completed(&it.host, &mut tui, ":e b<CR>:e c<CR>:e long<CR>");
    tui.frame(120, 30).unwrap();
    common::completed(&it.host, &mut tui, ":buffers<CR><C-w>p");
    let before = tui.frame(120, 30).unwrap();
    let after = tui.frame(120, 27).unwrap();
    let title = |f: &reovim_client_tui::Frame| {
        f.lines.iter().position(|s| s.trim_end() == ":buffers").unwrap()
    };
    assert_eq!(title(&after) + 3, title(&before));
    assert!(after.lines.last().unwrap().contains("long"));
    common::completed(&it.host, &mut tui, ":set");
    assert!(tui.frame(120, 27).unwrap().lines.last().unwrap().contains(":set"));
}

#[test]
fn a_retained_side_moves_when_the_header_appears_at_the_same_size() {
    let (it, mut tui) = Windows::with_tui("moving-side");
    common::completed(&it.host, &mut tui, ":set showtabline=2<CR>");
    common::completed(&it.host, &mut tui, ":e dir<CR><C-w>l");
    let before = tui.frame(120, 2).unwrap();
    assert!(before.lines[0].starts_with("dir"));
    let after = tui.frame(120, 3).unwrap();
    assert!(after.lines[1].starts_with("dir"), "{:?}", after.lines);
}

#[test]
fn a_window_listing_with_a_deleted_previous_draft_can_always_close() {
    for key in [":q<CR>", "ZZ", ":bd<CR>", ":bd!<CR>"] {
        dismiss_after_deletion(key, true);
        dismiss_after_deletion(key, false);
    }
}

fn dismiss_after_deletion(key: &str, other: bool) {
    let (it, mut tui) = Windows::with_tui("missing-previous");
    if other {
        common::completed(&it.host, &mut tui, ":e b<CR>:e a<CR>");
    }
    let prior = it.view(it.first).over;
    common::completed(&it.host, &mut tui, ":set explorer=window<CR>");
    common::completed(&it.host, &mut tui, ":e dir<CR>:bd a<CR>");
    let listing = it.view(it.first).over;
    assert!(ops::info(&it.host.own(), prior).is_err());
    let step = common::completed(&it.host, &mut tui, key);
    assert!(!matches!(step, reovim_client_tui::Step::Quit(_)));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.editor.text(), if other { "other\n" } else { "" });
    assert!(ops::info(&it.host.own(), listing).is_err());
}

#[test]
fn narrowing_closes_the_unfocused_explorer_in_a_background_tab() {
    let (it, mut tui) = Windows::with_tui("other-tab-shrink");
    tui.frame(120, 20).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let side = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<C-w>l:tabnew<CR>");
    tui.frame(50, 20).unwrap();
    assert!(it.api(|c| c.inspect(side)).is_err());
    common::completed(&it.host, &mut tui, "gTix<Esc>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.editor.text().starts_with("xalpha"));
}

#[test]
fn a_missing_listing_owner_refuses_close_without_losing_the_edit_window() {
    let (it, mut tui) = Windows::with_tui("refused-side-close");
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    tui.frame(120, 20).unwrap();
    common::completed(&it.host, &mut tui, ":e dir<CR>");
    let side = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, "<C-w>l:tabnew<CR>");
    // Inject a retired Plugin context while its parked shell still exists.
    let ctx = it.host.own();
    let owner = cell::resolve(&ctx, ROOT, "/self/vim/windows").unwrap();
    let h = ctx.open(owner, super::Rights::WRITE).unwrap();
    super::window_owner::Call(&mut (&ctx as &dyn Calls), h)
        .detach(side)
        .unwrap();
    ops::close(&ctx, h).unwrap();
    let frame = tui.frame(50, 20).unwrap();
    assert_eq!(frame.status, "close side window: Gone");
    assert!(it.api(|c| c.inspect(side)).is_ok());
    common::completed(&it.host, &mut tui, "i");
    let after = tui.frame(50, 20).unwrap();
    assert!(after.status.contains("INSERT"), "{}", after.status);
    common::completed(&it.host, &mut tui, "working<Esc>");
    assert_eq!(it.editor.text(), "working");
    common::completed(&it.host, &mut tui, ":nosuchcommand<CR>");
    let error = tui.frame(50, 20).unwrap();
    assert!(error.status.contains("E492"), "{}", error.status);
    common::completed(&it.host, &mut tui, ":messages<CR>");
    let messages = tui.frame(100, 30).unwrap();
    let warning = "tui [warn] close side window: Gone";
    assert_eq!(messages.lines.join("\n").matches(warning).count(), 1);
}

#[test]
fn a_refused_service_cannot_cover_the_command_line() {
    let (it, mut tui) = Windows::with_tui("refused-command");
    common::completed(&it.host, &mut tui, ":set");
    tui.service("pointer input", Err::<(), _>(Error::Denied));
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines.last().unwrap().starts_with(":set"));
}

#[test]
fn startup_reforms_the_listing_after_the_first_frame() {
    for form in ["float", "window"] {
        let editor = super::Editor::with_init(format!(
            "goto \"2\"\nset explorer={form}"
        ));
        editor.hold_init(true);
        let it = Windows::starting_at("init-listing", false, editor, Some("a"));
        it.rig.file("dir/visible-entry", b"x");
        let ctx = it.host.own();
        let service =
            cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
        it.editor.directory_provider(service, Some(it.source("dir")));
        let dev = ops::parent(&ctx, it.manager).unwrap();
        let mut tui =
            reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
        let first = tui.frame(100, 24).unwrap();
        let side = it.api(read_current).unwrap().window;
        assert_eq!(it.api(|c| c.inspect(side)).unwrap().place, "side");
        assert!(first.lines.iter().any(|s| s.starts_with("visible-entry")));
        it.editor.line(&ctx, "goto 2").unwrap();
        assert_eq!(it.editor.position().0, 1);
        it.editor.hold_init(false);
        tui.tick().unwrap();
        let changed = tui.frame(100, 24).unwrap();
        let now = it.api(read_current).unwrap().window;
        let expected = if form == "window" { "" } else { form };
        assert_eq!(it.api(|c| c.inspect(now)).unwrap().place, expected);
        assert!(it.api(|c| c.inspect(side)).is_err());
        assert!(changed.lines.iter().any(|s| s.contains("visible-entry")));
        assert_eq!(it.editor.position().0, 1, "{form}");
    }
}

#[test]
fn counted_window_closes_dismiss_a_placed_directory_listing() {
    for (form, cols) in [("side", 100), ("float", 100), ("side", 50)] {
        for keys in ["3<C-w>c", "2<C-w>q"] {
            close_listing(form, cols, keys);
        }
    }
}

fn held_directory_start(
    name: &str,
    init: &str,
) -> (Windows, reovim_client_tui::Tui) {
    let editor = super::Editor::with_init(init.into());
    editor.hold_init(true);
    let it = Windows::starting_at(name, false, editor, Some("a"));
    it.rig.file("dir/z.txt", b"from the listing\n");
    it.rig.file("u.txt", b"opened by init\n");
    let ctx = it.host.own();
    let service = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(service, Some(it.source("dir")));
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    let first = tui.frame(100, 20).unwrap();
    assert!(first.lines.iter().any(|s| s.starts_with("z.txt")));
    (it, tui)
}

fn directory_start(
    name: &str,
    init: &str,
) -> (Windows, reovim_client_tui::Tui) {
    let (it, mut tui) = held_directory_start(name, init);
    it.editor.hold_init(false);
    tui.tick().unwrap();
    let settled = tui.frame(100, 20).unwrap();
    assert!(settled.lines.iter().any(|s| s.contains("z.txt")), "{init}");
    (it, tui)
}

#[test]
fn directory_start_runs_init_in_the_file_window() {
    for (init, place) in [
        ("set number", "side"),
        ("set relativenumber", "side"),
        ("set cursorline", "side"),
        ("set explorer=side", "side"),
        ("set explorer=float", "float"),
        ("set explorer=window", ""),
        ("set number\nset explorer=side", "side"),
        ("set number\nset explorer=float", "float"),
        ("set number\nset explorer=window", ""),
        ("goto \"5\"", "side"),
        ("e u.txt", "side"),
        ("set explorer=side\ne u.txt", "side"),
        ("set explorer=float\ne u.txt", "float"),
        ("nosuch", "side"),
        ("", "side"),
    ] {
        let (it, mut tui) = directory_start("directory-start", init);
        let now = it.api(read_current).unwrap().window;
        assert_eq!(it.api(|c| c.inspect(now)).unwrap().place, place, "{init}");
        assert_eq!(it.editor.position().0, 0, "{init}");
        assert!(it.editor.text().contains("z.txt"), "{init}");
        if init.contains("e u.txt") {
            assert!(
                tui.frame(100, 20)
                    .unwrap()
                    .lines
                    .iter()
                    .any(|line| line.contains("opened by init")),
                "{init}"
            );
        }
        check_opened_options(&it, &mut tui, init);
    }
}

fn check_opened_options(
    it: &Windows,
    tui: &mut reovim_client_tui::Tui,
    init: &str,
) {
    common::completed(&it.host, tui, "G<CR>");
    assert_eq!(it.editor.text(), "from the listing\n", "{init}");
    for option in ["number", "relativenumber", "cursorline"] {
        it.editor.line(&it.host.own(), &format!("set {option}?")).unwrap();
        let value =
            if init.contains(&format!("set {option}")) { "on" } else { "off" };
        assert_eq!(it.editor.message(), format!("{option}: {value}"), "{init}");
    }
}

#[test]
fn directory_start_keeps_the_split_focused_by_init() {
    let (it, mut tui) = directory_start("directory-split", "vsplit");
    let now = it.api(read_current).unwrap().window;
    assert_ne!(now, it.first);
    assert_eq!(it.api(|c| c.inspect(now)).unwrap().place, "");
    assert_eq!(it.editor.text(), "alpha\nbeta\ngamma\ndelta\n");
    common::completed(&it.host, &mut tui, "<Space>e");
    check_opened_options(&it, &mut tui, "vsplit");
}

#[test]
fn directory_start_window_listing_restores_the_file_opened_by_init() {
    let (it, mut tui) =
        directory_start("directory-edit", "set explorer=window\ne u.txt");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(it.editor.text().contains("z.txt"));
    common::completed(&it.host, &mut tui, ":q<CR>");
    assert_eq!(it.editor.text(), "opened by init\n");
    common::completed(&it.host, &mut tui, ":explore dir<CR>");
    check_opened_options(&it, &mut tui, "");
}

#[test]
fn directory_start_restores_the_selected_entry_after_a_file_rebind() {
    let (it, mut tui) =
        held_directory_start("directory-row", "set explorer=window\ne u.txt");
    it.editor.line(&it.host.own(), "goto 2").unwrap();
    it.editor.hold_init(false);
    tui.tick().unwrap();
    tui.frame(100, 20).unwrap();
    common::completed(&it.host, &mut tui, "<CR>");
    assert_eq!(it.editor.text(), "from the listing\n");
}

#[test]
fn directory_start_window_listing_returns_to_the_shell_opened_by_init() {
    let (it, mut tui) =
        directory_start("directory-shell", "cd dir\nset explorer=window\ncli");
    assert!(it.editor.text().contains("z.txt"));
    common::completed(&it.host, &mut tui, ":q<CR>");
    common::completed(&it.host, &mut tui, "pwd<CR>");
    let shell = tui.frame(100, 20).unwrap();
    assert!(
        shell.lines.iter().any(|line| line.trim() == "/module/fs/root/dir")
    );
    common::completed(&it.host, &mut tui, "<C-d>");
    assert_eq!(it.editor.text(), "alpha\nbeta\ngamma\ndelta\n");
}

#[test]
fn directory_start_keeps_the_window_selected_by_init() {
    for (init, text) in
        [("tabnew", ""), ("new", ""), ("split u.txt", "opened by init\n")]
    {
        let (it, _tui) = directory_start("directory-focus", init);
        let current = it.api(read_current).unwrap().window;
        assert_ne!(current, it.first, "{init}");
        assert_eq!(it.api(|c| c.inspect(current)).unwrap().place, "", "{init}");
        assert_eq!(it.editor.text(), text, "{init}");
    }
}

#[test]
fn dismiss_a_listing_over_a_shared_unnamed_buffer() {
    shared_unnamed_listing("unnamed-listing", false);
}

#[test]
fn dismiss_a_startup_listing_over_a_shared_unnamed_buffer() {
    shared_unnamed_listing("unnamed-init-listing", true);
}

fn shared_unnamed_listing(name: &str, startup: bool) {
    let editor = if startup {
        super::Editor::with_init("set explorer=window\nsplit\ncli".into())
    } else {
        super::Editor::new()
    };
    editor.hold_init(startup);
    let it = Windows::starting_at(name, false, editor, None);
    let bar = reovim_plugin_bufferline::boot();
    it.host.load("bufferline", bar.module, bar.drivers).unwrap();
    it.rig.file("entry", b"from the listing\n");
    let ctx = it.host.own();
    let draft = it.view(it.first).over;
    let dev = ops::parent(&ctx, it.manager).unwrap();
    if startup {
        let provider = cell::resolve(&ctx, ROOT, "/self/directories/list");
        it.editor.directory_provider(provider.unwrap(), Some(it.source(".")));
    }
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    tui.frame(100, 24).unwrap();
    if startup {
        it.editor.hold_init(false);
        tui.tick().unwrap();
    } else {
        common::completed(&it.host, &mut tui, ":set explorer=window<CR>");
        common::completed(&it.host, &mut tui, ":split<CR>:e .<CR>");
    }
    let listing = it.api(read_current).unwrap().window;
    assert_ne!(listing, it.first);
    assert!(it.editor.text().contains("entry"));
    common::completed(&it.host, &mut tui, ":tabnew b<CR>iunsaved <Esc>");
    let edited = it.view(it.api(read_current).unwrap().window).over;
    assert_modified(&it, edited, b"unsaved other\n");
    common::completed(&it.host, &mut tui, "gT");
    let shown = tui.frame(100, 24).unwrap();
    assert!(shown.lines.iter().any(|row| row.contains("entry")));
    common::completed(&it.host, &mut tui, ":q<CR>");
    if startup {
        common::completed(&it.host, &mut tui, "pwd<CR>");
        let frame = tui.frame(100, 24).unwrap();
        assert!(frame.lines.iter().any(|s| s.trim() == "/module/fs/root"));
        common::completed(&it.host, &mut tui, "<C-d>");
    }
    let frame = tui.frame(100, 24).unwrap();
    assert!(frame.lines.iter().any(|row| row.contains("[No Name]")));
    assert_eq!(it.view(listing).over, draft);
    assert_eq!(it.view(it.first).over, draft);
    common::completed(&it.host, &mut tui, "gt");
    assert_eq!(it.view(it.api(read_current).unwrap().window).over, edited);
    assert_modified(&it, edited, b"unsaved other\n");
}

#[test]
fn startup_listing_refusal_is_visible_in_the_init_shell_once() {
    let editor =
        super::Editor::with_init("set explorer=window\ns/^/x/\ncli!".into());
    editor.hold_init(true);
    let it = Windows::starting_at("listing-refused", false, editor, None);
    let draft = it.view(it.first).over;
    let notices = reovim_plugin_notifications::boot();
    it.host.load("notifications", notices.module, notices.drivers).unwrap();
    let ctx = it.host.own();
    let provider = cell::resolve(&ctx, ROOT, "/self/directories/list").unwrap();
    it.editor.directory_provider(provider, Some(it.source("dir")));
    let dev = ops::parent(&ctx, it.manager).unwrap();
    let mut tui = reovim_client_tui::Tui::open(it.host.clone(), dev).unwrap();
    tui.frame(100, 24).unwrap();
    it.editor.hold_init(false);
    tui.tick().unwrap();
    let row = "E37: No write since last change (add ! to override)";
    let frame = tui.frame(100, 24).unwrap();
    assert!(frame.lines.iter().any(|s| s.trim_end().ends_with(" >")));
    assert_eq!(frame.status.trim_end(), row);
    common::completed(&it.host, &mut tui, "<C-d>");
    assert_modified(&it, draft, b"x");
    let history = cell::resolve(&ctx, ROOT, "/self/notifications/history");
    let history =
        String::from_utf8(ops::bytes(&ctx, history.unwrap()).unwrap()).unwrap();
    assert_eq!(history.matches(row).count(), 1, "{history}");
}

#[test]
fn a_replaced_dismissal_request_leaves_the_selected_file_open() {
    let (it, mut tui) =
        directory_start("replaced-dismissal", "set explorer=window\ncli");
    let ctx = it.host.own();
    it.editor.line(&ctx, "q").unwrap();
    reovim_client_region::Region::of(&ctx)
        .unwrap()
        .asks(&ctx, open::Ask { target: it.source("b"), ..empty() })
        .unwrap();
    tui.tick().unwrap();
    let frame = tui.frame(100, 20).unwrap();
    assert!(frame.lines.iter().any(|s| s.starts_with("other")));
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn directory_start_does_not_reopen_a_tool_requested_from_another_window() {
    let init = concat!(
        "use client.windows\nuse client.open\n",
        "manager = windows.at /self/dev/windows\n",
        "origin = (windows.current manager).window\n",
        "set explorer=window\n",
        "tool = windows.place manager -origin origin ",
        "-ask (open.Ask -target (resource /module/fs/root/b) ",
        "-plugin \"vim\" -name \"bottom\" -line 0 -locator \"\") ",
        "-place \"bottom\" -content_lines 1 -retain=False\n",
        "cli\n",
    );
    let (it, mut tui) = held_directory_start("directory-other-tool", init);
    it.editor.hold_init(false);
    tui.tick().unwrap();
    let frame = tui.frame(100, 20).unwrap();
    assert!(frame.lines.iter().any(|s| s.starts_with("z.txt")));
    assert!(frame.lines.iter().any(|s| s.starts_with("bottom")));
    common::completed(&it.host, &mut tui, ":q<CR>");
    tui.tick().unwrap();
    let frame = tui.frame(100, 20).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(frame.lines.iter().any(|s| s.starts_with("alpha")));
}

#[test]
fn leaving_a_split_with_a_side_listing_discards_only_its_last_view() {
    use reovim_client_tui::Step;
    let (it, mut tui) = Windows::with_tui("leave-side");
    let keys = "ix<Esc>:vs b<CR>iy<Esc>:e dir<CR><C-w>l";
    common::completed(&it.host, &mut tui, keys);
    assert!(it.editor.text().starts_with("yother"));
    common::completed(&it.host, &mut tui, "<C-w>vZQ");
    assert!(it.editor.text().starts_with("yother"));
    common::completed(&it.host, &mut tui, ":q!<CR>");
    assert!(it.editor.text().starts_with("xalpha"));
    assert_eq!(common::completed(&it.host, &mut tui, "ZQ"), Step::Quit(0));
    assert_eq!(it.rig.disk("b"), b"other\n");
}

#[test]
fn leaving_with_hide_preserves_the_edit_and_refuses_the_last_window() {
    let (it, mut tui) = Windows::with_tui("leave-hide");
    common::completed(&it.host, &mut tui, ":vs b<CR>iy<Esc>:hid<CR>");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, ":hide<CR>");
    assert_eq!(it.editor.message(), "E444: Cannot close last window");
    common::completed(&it.host, &mut tui, ":e b<CR>");
    assert!(it.editor.text().starts_with("yother"));
}

#[test]
fn explorer_opens_the_current_version_of_a_shown_file() {
    let (it, mut tui) = Windows::with_tui("explorer-reload");
    it.rig.file("dir/note", b"old\n");
    common::completed(&it.host, &mut tui, ":e dir/note<CR><Space>e");
    it.rig.file("dir/note", b"outside\n");
    common::completed(&it.host, &mut tui, "j<CR>");
    assert_eq!(it.editor.text(), "outside\n");
}
