//! Tool windows share the Client's geometry and input routing.

use super::{Windows, common, empty, read_current, windows};
use reovim_client_api::{open, window};
use reovim_kernel_interface::{Error, Rd};
use reovim_sdk::{decode, look, ops};

fn place(it: &Windows, name: &str, lines: u64) -> Result<Rd, Error> {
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
    it.focus(it.first);
    let frame = tui.frame(59, 20).unwrap();
    assert_eq!(frame.lines[0].trim_end(), "side");
    assert_eq!(size(&it, side), window::Size { cols: 59, rows: 19 });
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
    assert_eq!(size(&it, modal), window::Size { cols: 59, rows: 11 });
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
fn resizing_to_a_modal_side_tool_preserves_a_pending_command() {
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
            })
        })
        .unwrap();
    it.focus(it.first);
    tui.frame(100, 30).unwrap();
    common::completed(&it.host, &mut tui, ":set");
    let frame = tui.frame(59, 20).unwrap();
    assert!(frame.lines.iter().any(|line| line.trim() == "side"));
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    common::completed(&it.host, &mut tui, " nu<CR>");
    assert!(super::options(&it, it.first).number);
    assert!(!super::options(&it, side).number);
    let frame = tui.frame(59, 20).unwrap();
    assert_eq!(frame.lines[0].trim_end(), "side");
    let before = ops::bytes(&it.host.own(), it.view(it.first).over).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, side);
    common::completed(&it.host, &mut tui, "x");
    let after = ops::bytes(&it.host.own(), it.view(it.first).over).unwrap();
    assert_eq!(after, before);
    assert_eq!(it.editor.text(), "ther\n");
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
fn resizing_to_a_modal_side_tool_keeps_a_write_in_its_file() {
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
    assert_eq!(frame.lines[0].trim_end(), "side");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    source.complete(Ok(()));
    common::settled(&it.host, &mut tui);
    assert_eq!(source.bytes(), b"xbefore\n");
    tui.frame(59, 20).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, side);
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
fn forced_buffer_changes_from_a_listing_replace_an_unnamed_origin() {
    let routes = [
        (":e! b<CR>", "other\n"),
        (":b! 1<CR>", "other\n"),
        (":bn!<CR>", "alpha\nbeta\ngamma\ndelta\n"),
        (":bp!<CR>", "other\n"),
        (":e! #<CR>", "other\n"),
    ];
    for (keys, expected) in routes {
        let (it, mut tui) = Windows::with_tui("redirect-forced");
        common::completed(&it.host, &mut tui, ":e b<CR>");
        it.api(|c| c.show(windows::Show { window: it.first, ask: empty() }))
            .unwrap();
        common::completed(&it.host, &mut tui, "iKEEP<Esc>:ls<CR>");
        common::completed(&it.host, &mut tui, keys);
        assert_eq!(it.api(read_current).unwrap().window, it.first, "{keys}");
        assert_eq!(it.editor.text(), expected, "{keys}");
    }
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
    common::completed(&it.host, &mut tui, "ZZ");
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert!(reovim_rig::status(&mut tui).contains("Command not supported"));
    common::completed(&it.host, &mut tui, ":e b<CR>");
    assert_eq!(it.editor.text(), "other\n");
}

#[test]
fn switching_tabs_focuses_the_frontmost_modal_side_tool() {
    let (it, mut tui) = Windows::with_tui("side-tab");
    let side = place(&it, "side", 2).unwrap();
    it.focus(it.first);
    tui.frame(100, 30).unwrap();
    common::completed(&it.host, &mut tui, ":tabnew<CR>");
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
fn redirected_container_checks_the_modified_named_destination() {
    let (it, mut tui) = Windows::with_tui("tool-container");
    common::completed(&it.host, &mut tui, "iKEEP<Esc>:ls<CR>");
    let tool = it.api(read_current).unwrap().window;
    common::completed(&it.host, &mut tui, ":explore dir<CR>");
    assert_eq!(it.api(read_current).unwrap().window, tool);
    assert!(reovim_rig::status(&mut tui).contains("E37:"));
}
