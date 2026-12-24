//! Floating lifecycle through the public manager.

use super::{Error, NONE, Rd, Windows, read_current, windows};

pub const fn placement(
    window: Rd,
    anchor: Rd,
    focusable: bool,
) -> windows::Float {
    windows::Float {
        window,
        anchor,
        at: 0,
        corner: 0,
        row: 2,
        col: 3,
        width: 12,
        height: 4,
        z: 50,
        focusable,
        mouse: true,
    }
}

#[test]
fn floating_keeps_identity_buffer_and_focus_then_tiles_again() {
    let it = Windows::new("float-lifecycle");
    let added = it.split();
    let before = it.api(|call| call.inspect(added)).unwrap();
    let request = placement(added, it.first, true);
    it.api(|call| call.floating(request.clone())).unwrap();
    let shown = it.api(|call| call.inspect(added)).unwrap();
    assert!(shown.floating);
    assert_eq!(shown.over, before.over);
    assert_eq!(shown.view, before.view);
    assert_eq!(it.api(read_current).unwrap().window, added);
    assert_eq!(it.api(|call| call.placement(added)).unwrap().request, request);
    it.api(|call| call.focus(focus(it.first))).unwrap();
    it.api(|call| call.focus(focus(added))).unwrap();
    it.api(|call| call.tile(added)).unwrap();
    assert!(!it.api(|call| call.inspect(added)).unwrap().floating);
    assert_eq!(it.api(|call| call.placement(added)), Err(Error::Invalid));
}

#[test]
fn nonfocusable_float_restores_editing_and_refuses_focus() {
    let it = Windows::new("float-no-focus");
    let added = it.split();
    it.api(|call| {
        call.show(windows::Show {
            window: added,
            ask: super::open::Ask { target: it.source("b"), ..super::empty() },
        })
    })
    .unwrap();
    it.api(|call| call.floating(placement(added, NONE, false))).unwrap();
    assert_eq!(it.api(read_current).unwrap().window, it.first);
    assert_eq!(it.api(|call| call.focus(focus(added))), Err(Error::Invalid));
    it.typed("ix<Esc>");
    let ctx = it.host.own();
    assert_eq!(
        reovim_sdk::ops::bytes(&ctx, it.view(it.first).over).unwrap(),
        b"xalpha\nbeta\ngamma\ndelta\n"
    );
    assert_eq!(
        reovim_sdk::ops::bytes(&ctx, it.view(added).over).unwrap(),
        b"other\n"
    );
}

#[test]
fn invalid_float_configuration_preserves_layout() {
    let it = Windows::new("float-refusal");
    assert_eq!(
        it.api(|call| call.floating(placement(it.first, NONE, true))),
        Err(Error::Busy)
    );
    let added = it.split();
    let before = it.api(read_current).unwrap();
    let mut invalid = placement(added, added, true);
    assert_eq!(
        it.api(|call| call.floating(invalid.clone())),
        Err(Error::Invalid)
    );
    invalid.anchor = NONE;
    invalid.height = 0;
    assert_eq!(it.api(|call| call.floating(invalid)), Err(Error::Invalid));
    assert_eq!(it.api(read_current).unwrap(), before);
    assert!(!it.api(|call| call.inspect(added)).unwrap().floating);
}

#[test]
fn closing_anchor_retires_dependent_chain_and_restores_live_focus() {
    let it = Windows::new("float-anchor-gone");
    let anchor = it.split();
    let one = it.split();
    it.api(|call| call.floating(placement(one, anchor, true))).unwrap();
    let two = it
        .api(|call| {
            call.split(windows::Split {
                window: anchor,
                ask: super::empty(),
                axis: 2,
                before: false,
                size: 0,
            })
        })
        .unwrap();
    it.api(|call| call.floating(placement(two, one, true))).unwrap();
    assert_eq!(
        it.api(|call| call.floating(placement(one, two, true))),
        Err(Error::Invalid)
    );
    it.api(|call| call.close(anchor)).unwrap();
    for window in [anchor, one, two] {
        assert_eq!(it.api(|call| call.inspect(window)), Err(Error::Gone));
    }
    assert_eq!(it.api(read_current).unwrap().window, it.first);
}

const fn focus(window: Rd) -> windows::Focus {
    windows::Focus { window, direction: String::new() }
}

fn decoration(
    it: &Windows,
    window: Rd,
    value: Option<reovim_client_api::windows::window_looks::Decoration>,
) -> Result<reovim_client_api::windows::window_looks::Decoration, Error> {
    use reovim_client_api::windows::window_looks;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::{cell, ops};
    let ctx = it.host.own();
    let rd = cell::resolve(&ctx, window, "decoration")?;
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE))?;
    let mut calls: &dyn Calls = &ctx;
    let mut call = window_looks::Call(&mut calls, h);
    if let Some(value) = value {
        call.configure(value)?;
    }
    let result = call.current();
    ops::close(&ctx, h)?;
    result
}

fn border() -> reovim_client_api::windows::window_looks::Decoration {
    reovim_client_api::windows::window_looks::Decoration {
        border: "┌─┐│┘─└│".chars().map(|c| c.to_string()).collect(),
        title: "Title".into(),
        look: 0,
    }
}

#[test]
fn decoration_validates_before_change_and_title_changes_only_paint() {
    let it = Windows::new("float-decoration");
    assert_eq!(decoration(&it, it.first, Some(border())), Err(Error::Invalid));
    let added = it.split();
    it.api(|call| call.floating(placement(added, NONE, true))).unwrap();
    let before = it.api(read_current).unwrap().revision;
    let original = decoration(&it, added, Some(border())).unwrap();
    let bordered = it.api(read_current).unwrap().revision;
    assert!(bordered > before);
    let mut title = original;
    title.title = "Renamed".into();
    decoration(&it, added, Some(title.clone())).unwrap();
    assert_eq!(it.api(read_current).unwrap().revision, bordered);
    let mut malformed = title.clone();
    malformed.border[0] = "界".into();
    assert_eq!(decoration(&it, added, Some(malformed)), Err(Error::Invalid));
    assert_eq!(decoration(&it, added, None), Ok(title));
}

#[test]
fn tui_layers_a_bordered_float_over_splits_and_reflows_on_resize() {
    let (it, mut tui) = Windows::with_tui("float-tui-layers");
    it.split();
    let added = it.split();
    it.api(|call| {
        call.show(windows::Show {
            window: added,
            ask: super::open::Ask { target: it.source("b"), ..super::empty() },
        })
    })
    .unwrap();
    it.api(|call| call.floating(placement(added, NONE, true))).unwrap();
    decoration(&it, added, Some(border())).unwrap();
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[0].contains("alpha"));
    assert!(frame.lines[2].contains("┌Title"), "{:?}", frame.lines);
    assert!(frame.lines[3].contains("│other"));
    assert_eq!(frame.cursor, (3, 4));
    let mut named = border();
    named.title = "a\x1b\nb".into();
    decoration(&it, added, Some(named)).unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[2].contains("┌a^[^Jb"), "{:?}", frame.lines);
    decoration(&it, added, Some(border())).unwrap();
    let small = tui.frame(10, 6).unwrap();
    assert!(small.lines.iter().any(|line| line.contains("┌Title")));
    assert!(small.lines.iter().all(|line| {
        line.chars().map(reovim_client_api::width).sum::<usize>() <= 10
    }));
    assert!(small.cursor.0 < 6 && small.cursor.1 < 10);
    let tiny = tui.frame(1, 1).unwrap();
    assert_eq!(tiny.cursor, (0, 0));
}

fn floating_source(it: &Windows, name: &str) -> Rd {
    let window = it
        .api(|call| {
            call.split(windows::Split {
                window: it.first,
                ask: super::open::Ask {
                    target: it.source(name),
                    ..super::empty()
                },
                axis: 1,
                before: false,
                size: 0,
            })
        })
        .unwrap();
    it.api(|call| call.floating(placement(window, NONE, true))).unwrap();
    window
}

#[test]
fn z_ties_use_creation_order_and_tabs_hide_their_floats() {
    let (it, mut tui) = Windows::with_tui("float-z-tabs");
    it.rig.file("c", b"newer\n");
    let older = floating_source(&it, "b");
    let newer = floating_source(&it, "c");
    it.api(|call| call.floating(placement(older, NONE, true))).unwrap();
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[2].contains("newer"));
    let mut raised = placement(older, NONE, true);
    raised.z = 51;
    it.api(|call| call.floating(raised)).unwrap();
    tui.tick().unwrap();
    assert!(tui.frame(80, 23).unwrap().lines[2].contains("other"));
    let original = it.api(read_current).unwrap().tab;
    it.tabs(|call| {
        call.create(super::open::Ask {
            target: it.source("a"),
            ..super::empty()
        })
    })
    .unwrap();
    tui.tick().unwrap();
    assert!(
        !tui.frame(80, 23)
            .unwrap()
            .lines
            .iter()
            .any(|line| line.contains("newer") || line.contains("other"))
    );
    it.tabs(|call| call.select(original)).unwrap();
    tui.tick().unwrap();
    assert!(
        tui.frame(80, 23)
            .unwrap()
            .lines
            .iter()
            .any(|line| line.contains("other"))
    );
    assert!(it.api(|call| call.inspect(newer)).unwrap().floating);
}

#[test]
fn cursor_anchor_uses_the_current_projected_cell_and_can_cover_tabline() {
    let (it, mut tui) = Windows::with_tui("float-cursor-anchor");
    let added = floating_source(&it, "b");
    it.focus(it.first);
    super::common::completed(&it.host, &mut tui, "jl");
    let mut request = placement(added, it.first, false);
    request.at = 1;
    request.row = 1;
    request.col = 2;
    it.api(|call| call.floating(request)).unwrap();
    tui.tick().unwrap();
    let frame = tui.frame(80, 23).unwrap();
    assert!(frame.lines[2][3..].starts_with("other"));
    super::common::completed(&it.host, &mut tui, "j");
    assert!(tui.frame(80, 23).unwrap().lines[3][3..].starts_with("other"));
    super::common::completed(&it.host, &mut tui, ":set showtabline=2<CR>");
    assert!(tui.frame(80, 23).unwrap().lines[0].starts_with(" a "));
    let mut request = placement(added, NONE, false);
    request.row = -1;
    request.col = 0;
    it.api(|call| call.floating(request)).unwrap();
    tui.tick().unwrap();
    assert!(tui.frame(80, 23).unwrap().lines[0].starts_with("other"));
    let bufferline = reovim_plugin_bufferline::boot();
    it.host.load("bufferline", bufferline.module, bufferline.drivers).unwrap();
    tui.tick().unwrap();
    assert!(tui.frame(80, 23).unwrap().lines[0].starts_with("other"));
}

#[test]
fn sourced_script_uses_the_public_float_consumer() {
    let (it, mut tui) = Windows::with_tui("float-script-consumer");
    it.rig.file(
        "float.fipe",
        concat!(
            "use client.windows\nuse client.open\n",
            "manager = windows.at /self/dev/windows\n",
            "origin = (windows.current manager).window\n",
            "popup = windows.split manager -window origin ",
            "-ask (open.Ask -target (resource /module/fs/root/b) ",
            "-plugin \"\" -name \"\" -line 0 -locator \"\") ",
            "-axis 1 -before=False -size 0\n",
            "windows.floating manager -window popup -anchor origin ",
            "-at 0 -corner 0 -row 1 -col 2 -width 20 -height 4 ",
            "-z 50 -focusable=False -mouse=False\n",
        )
        .as_bytes(),
    );
    super::common::completed(&it.host, &mut tui, ":source float.fipe<CR>");
    let frame = tui.frame(80, 23).unwrap();
    assert!(
        frame.lines.iter().any(|line| line.contains("other")),
        "message: {}; frame: {:?}",
        it.editor.message(),
        frame.lines
    );
}

#[test]
fn anchor_close_preflights_the_dependent_float_pending_save() {
    let it = Windows::new("float-anchor-pending-save");
    let source = super::SaveSource::new(b"before\n");
    it.rig.load("controlled", source.booted()).unwrap();
    let target = reovim_sdk::cell::resolve(
        &it.host.own(),
        reovim_sdk::walk::ROOT,
        "/module/controlled/file",
    )
    .unwrap();
    let anchor = it.split();
    let writer = it.split();
    it.api(|call| {
        call.show(windows::Show {
            window: writer,
            ask: super::open::Ask {
                target,
                plugin: "vim".into(),
                ..super::empty()
            },
        })
    })
    .unwrap();
    it.api(|call| call.floating(placement(writer, anchor, true))).unwrap();
    it.typed("ix<Esc>:w<CR>");
    assert!(source.started());
    let before = it.api(read_current).unwrap();
    let float = it.api(|call| call.placement(writer)).unwrap();
    assert_eq!(it.api(|call| call.close(anchor)), Err(Error::Busy));
    assert_eq!(it.api(read_current).unwrap(), before);
    assert_eq!(it.api(|call| call.placement(writer)).unwrap(), float);
    source.complete(Ok(()));
    it.view(writer);
    it.api(|call| call.close(anchor)).unwrap();
    assert_eq!(it.api(|call| call.inspect(writer)), Err(Error::Gone));
    assert_eq!(source.bytes(), b"xbefore\n");
}

#[test]
fn tiling_hands_input_between_different_owners() {
    let (it, mut tui) = Windows::with_tui("float-tile-owner-handover");
    let added = it.split();
    it.api(|call| {
        call.show(windows::Show {
            window: added,
            ask: super::open::Ask {
                target: it.source("b"),
                plugin: "other".into(),
                ..super::empty()
            },
        })
    })
    .unwrap();
    it.api(|call| call.floating(placement(added, NONE, true))).unwrap();
    it.focus(it.first);
    it.api(|call| call.tile(added)).unwrap();
    super::common::completed(&it.host, &mut tui, "ix<Esc>");
    let ctx = it.host.own();
    assert_eq!(
        reovim_sdk::ops::bytes(&ctx, it.view(added).over).unwrap(),
        b"xother\n"
    );
    assert_eq!(
        reovim_sdk::ops::bytes(&ctx, it.view(it.first).over).unwrap(),
        b"alpha\nbeta\ngamma\ndelta\n"
    );
}

#[test]
fn title_and_position_changes_request_frames_without_editor_input() {
    let (it, mut tui) = Windows::with_tui("float-live-paint");
    let added = floating_source(&it, "b");
    decoration(&it, added, Some(border())).unwrap();
    tui.tick().unwrap();
    tui.frame(80, 23).unwrap();
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Same);
    let before = it.api(read_current).unwrap().revision;
    let mut renamed = border();
    renamed.title = "Renamed".into();
    decoration(&it, added, Some(renamed)).unwrap();
    assert_eq!(it.api(read_current).unwrap().revision, before);
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Changed);
    assert!(
        tui.frame(80, 23)
            .unwrap()
            .lines
            .iter()
            .any(|line| line.contains("Renamed"))
    );
    let mut moved = placement(added, NONE, true);
    moved.row = 5;
    it.api(|call| call.floating(moved)).unwrap();
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Changed);
    assert!(tui.frame(80, 23).unwrap().lines[5].contains("Renamed"));
}

#[test]
fn tile_inserts_beside_the_focused_tiled_window() {
    let it = Windows::new("float-tile-focused-origin");
    let target = it.split();
    let added = it.split();
    it.api(|call| call.floating(placement(added, NONE, true))).unwrap();
    it.focus(target);
    it.api(|call| call.tile(added)).unwrap();
    let current = it.api(read_current).unwrap();
    let tab = it.tabs(|call| call.inspect(current.tab)).unwrap();
    let root = it.api(|call| call.node(tab.root)).unwrap();
    let first = it.api(|call| call.node(root.first)).unwrap();
    let second = it.api(|call| call.node(root.second)).unwrap();
    assert_eq!(first.window, it.first);
    assert_eq!(second.axis, 2);
    assert_eq!(it.api(|call| call.node(second.first)).unwrap().window, target);
    assert_eq!(it.api(|call| call.node(second.second)).unwrap().window, added);
}

#[test]
fn geometry_refuses_an_old_tree_after_a_warm_allocation() {
    use reovim_client_api::windows::geometry;
    use reovim_kernel_interface::{Calls, Rights};
    use reovim_sdk::{cell, ops, walk::ROOT};
    let (it, mut tui) = Windows::with_tui("float-geometry-revision");
    let ctx = it.host.own();
    let provider =
        cell::resolve(&ctx, ROOT, "/self/tui-geometry/geometry").unwrap();
    let h = ctx.open(provider, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut call = geometry::Call(&mut calls, h);
    let current = it.api(read_current).unwrap();
    let tab = it.tabs(|call| call.inspect(current.tab)).unwrap();
    let old = geometry::Tree {
        root: tab.root,
        revision: current.revision,
        zoom: NONE,
        size: call.bounds().unwrap(),
    };
    let areas = call
        .allocate(geometry::Page { tree: old.clone(), after: NONE })
        .unwrap();
    assert!(areas.items.iter().any(|area| area.window == it.first));
    let added = it.split();
    assert_eq!(
        call.allocate(geometry::Page { tree: old, after: NONE }),
        Err(Error::Stale)
    );
    tui.tick().unwrap();
    let current = it.api(read_current).unwrap();
    let tab = it.tabs(|call| call.inspect(current.tab)).unwrap();
    let size = call.bounds().unwrap();
    let areas = call
        .allocate(geometry::Page {
            tree: geometry::Tree {
                root: tab.root,
                revision: current.revision,
                zoom: NONE,
                size,
            },
            after: NONE,
        })
        .unwrap();
    assert!(areas.items.iter().any(|area| area.window == added));
    ops::close(&ctx, h).unwrap();
}
