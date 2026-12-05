//! Public looks, window facts and source-preserving input journeys.

use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_api::{NONE, looks, windows::windows};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::rc::Rc;

fn scene(name: &str, text: &[u8]) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    let (host, editor, tui) = open_scene(&rig, text);
    (rig, host, editor, tui)
}

fn open_scene(rig: &Rig, text: &[u8]) -> (Rc<Host>, Rc<Editor>, Tui) {
    rig.file("one.rs", text);
    let host = rig.utilities();
    let plugin = reovim_plugin_indent::boot();
    host.load("indent", plugin.module, plugin.drivers).unwrap();
    let editor = Editor::new();
    let held = editor.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), held.booted())));
    let tui =
        opened(&host, table, Clip::none(), "", Some("one.rs"), None).unwrap();
    (host, editor, tui)
}

fn facts(host: &Host, window: Rd) -> Result<windows::Facts, Error> {
    let own = host.own();
    let rd = cell::resolve(&own, ROOT, "/self/dev/windows")?;
    let h = own.open(rd, Rights::READ)?;
    let result = windows::Call(&mut (&own as &dyn Calls), h).facts(window);
    ops::close(&own, h)?;
    result
}

fn lines(
    host: &Host,
    window: Rd,
    len: u64,
) -> Result<Vec<looks::Virtual>, Error> {
    let own = host.own();
    let rd = cell::resolve(&own, ROOT, "/self/indent/0/looks")?;
    let h = own.open(rd, Rights::READ)?;
    let result = looks::Call(&mut (&own as &dyn Calls), h)
        .lines(looks::Range { from: 0, to: len, window });
    ops::close(&own, h)?;
    result
}

#[test]
fn indent_advice_settles_at_the_view_edge_after_undo_and_redo() {
    let rig = Rig::new("indent-undo-redo");
    rig.load("syntax", reovim_rig::syntax::boot()).unwrap();
    let (_, _, mut tui) = open_scene(&rig, b"head\n    \nnext\n");
    typed(&mut tui, ":set sw=2<CR>A!<Esc>u<C-r>");
    let shown = tui.frame(80, 3).unwrap();
    assert_eq!(shown.lines[0], "head!");
    assert_eq!(shown.lines[1].trim_end(), "│ │");
    assert_eq!(tui.frame(80, 3).unwrap().lines, shown.lines);
    assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Same);
}

#[test]
fn mixed_tabs_blank_lines_and_toggle_keep_source_columns() {
    let source = b"fn one() {\n \t  value();\n\n    next();\n}\n";
    let (_rig, host, editor, mut tui) = scene("indent-source", source);
    typed(&mut tui, ":set ts=4 sw=2<CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[1], "│ │ │ value();");
    assert_eq!(shown.lines[2], "│ │ │");
    assert_eq!(shown.lines[3], "│ │ next();");
    assert_eq!(editor.position(), (0, 0));
    let current = facts(&host, NONE).unwrap();
    assert_eq!((current.tabstop, current.shiftwidth), (4, 2));
    assert!(current.focused);
    let own = host.own();
    assert_eq!(ops::bytes(&own, current.over).unwrap(), source);
    typed(&mut tui, ":set noindentguides<CR>");
    assert_eq!(frame(&mut tui).lines[1], "      value();");
    assert!(!facts(&host, NONE).unwrap().indentguides);
    typed(&mut tui, ":set indentguides<CR>jA!<Esc>u");
    assert_eq!(frame(&mut tui).lines[1], "│ │ │ value();");
    assert_eq!(ops::bytes(&own, current.over).unwrap(), source);
}

#[test]
fn facts_refuse_stale_edits_and_fold_changes_without_executing_input() {
    let (_rig, host, _, mut tui) =
        scene("indent-facts", b"head {{{\n    inside\nend }}}\n    tail\n");
    frame(&mut tui);
    let before = facts(&host, NONE).unwrap();
    typed(&mut tui, "iX<Esc>");
    assert_eq!(facts(&host, NONE), Err(Error::Stale));
    frame(&mut tui);
    let after = facts(&host, NONE).unwrap();
    assert_ne!(before.generation, after.generation);
    typed(&mut tui, "zc");
    assert_eq!(facts(&host, NONE), Err(Error::Stale));
    let shown = frame(&mut tui);
    assert!(shown.lines[0].contains("3 lines"));
    let folded = facts(&host, NONE).unwrap();
    assert!(folded.segments.iter().all(|s| s.line >= 3));
    assert_eq!(shown.lines[1], "    tail");
}

#[test]
fn inspected_byte_bound_refuses_and_preserves_the_buffer() {
    let source = format!("  {}\n", "x".repeat(65_536));
    let (_rig, host, _, mut tui) = scene("indent-bound", source.as_bytes());
    typed(&mut tui, ":set sw=2<CR>");
    frame(&mut tui);
    let current = facts(&host, NONE).unwrap();
    assert_eq!(
        lines(
            &host,
            cell::resolve(&host.own(), ROOT, "/self/dev/windows/0").unwrap(),
            source.len() as u64
        ),
        Err(Error::NoSpace)
    );
    assert_eq!(
        ops::bytes(&host.own(), current.over).unwrap(),
        source.as_bytes()
    );
}

#[test]
fn two_windows_keep_options_and_guide_pointer_hits_independent() {
    use reovim_client_api::windows::pointer_rows;
    let (_rig, host, editor, mut tui) = scene("indent-windows", b"\tvalue\n");
    typed(&mut tui, ":set ts=4 sw=2<CR><C-w>v:set ts=8 sw=4<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].contains("│ │ value"));
    assert!(shown.lines[0].contains("│   │   value"));
    let position = editor.position();
    let own = host.own();
    for (id, tabstop, shiftwidth) in [(0, 4, 2), (1, 8, 4)] {
        let window =
            cell::resolve(&own, ROOT, &format!("/self/dev/windows/{id}"))
                .unwrap();
        let current = facts(&host, window).unwrap();
        assert_eq!(
            (current.tabstop, current.shiftwidth),
            (tabstop, shiftwidth)
        );
        let rd = ops::lookup(&own, window, "layout").unwrap();
        let h = own.open(rd, Rights::READ).unwrap();
        let mut map = pointer_rows::Call(&mut (&own as &dyn Calls), h);
        let stamp = map.metrics().unwrap().stamp;
        let hit = map.hit(pointer_rows::Hit { stamp, row: 0, col: 2 }).unwrap();
        assert_eq!(hit.cursor, 0);
        ops::close(&own, h).unwrap();
    }
    assert_eq!(editor.position(), position);
    typed(&mut tui, ":set noindentguides<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].contains("│ │ value"));
    assert!(!shown.lines[0].contains("│   │   value"));
    host.unload("indent").unwrap();
    tui.tick().unwrap();
    let shown = frame(&mut tui);
    assert!(shown.lines[0].contains("    value"));
    assert!(!shown.lines[0].contains("│ │ value"));
}

#[test]
fn pending_input_is_not_consumed_by_facts_reads() {
    use reovim_client_api::notation::keys;
    let (_rig, host, editor, mut tui) = scene("indent-passive", b"  value\n");
    frame(&mut tui);
    let position = editor.position();
    let before = facts(&host, NONE).unwrap();
    let own = host.own();
    let ingress =
        cell::resolve(&own, ROOT, "/self/dev/input/keyboard").unwrap();
    let key = keys("j").unwrap()[0];
    ops::put(&own, ingress, key.code().to_le_bytes().to_vec()).unwrap();
    assert_eq!(facts(&host, NONE).unwrap(), before);
    assert_eq!(editor.position(), position);
}

#[test]
fn overlay_validation_rejects_midline_anchors_and_nonoverlay_columns() {
    let source = b"x y\n";
    let (_rig, host, _, mut tui) = scene("overlay-validation", source);
    typed(&mut tui, ":set noindentguides<CR>");
    let item = |at, placement, column, text: &str| looks::Virtual {
        at,
        placement,
        column,
        text: text.into(),
        style: 0,
        priority: 10,
        until: 0,
    };
    reovim_rig::looks::virtuals(
        &host,
        "overlays",
        vec![
            item(1, looks::Virtual::OVERLAY, 1, "BAD"),
            item(0, looks::Virtual::COL, 1, "SHIFT"),
            item(0, looks::Virtual::OVERLAY, 1, "│"),
            item(0, looks::Virtual::OVERLAY, 0, "X"),
        ],
    )
    .unwrap();
    tui.tick().unwrap();
    assert_eq!(frame(&mut tui).lines[0], "x│y");
    assert_eq!(
        ops::bytes(&host.own(), facts(&host, NONE).unwrap().over).unwrap(),
        source
    );
}

#[test]
fn guides_share_the_text_frame_with_virtual_rows_on_motion_and_scroll() {
    let source = "    value\n".repeat(80);
    let (_rig, host, _, mut tui) = scene("indent-virtuals", source.as_bytes());
    typed(&mut tui, ":set sw=2<CR>");
    let item = |placement, text: &str| looks::Virtual {
        at: 0,
        placement,
        column: 0,
        text: text.into(),
        style: 0,
        priority: 1,
        until: 0,
    };
    reovim_rig::looks::virtuals(
        &host,
        "virtual-rows",
        vec![
            item(looks::Virtual::ABOVE, "above"),
            item(looks::Virtual::BELOW, "below"),
        ],
    )
    .unwrap();
    tui.tick().unwrap();
    for keys in ["", "j", "30G", "k", "gg"] {
        typed(&mut tui, keys);
        let shown = frame(&mut tui);
        assert!(shown.lines.iter().any(|s| s.contains("│ │ value")));
        assert!(
            shown
                .lines
                .iter()
                .filter(|s| s.contains("value"))
                .all(|s| s.contains("│ │ value"))
        );
        let current = facts(&host, NONE).unwrap();
        assert!(current.segments.iter().all(|s| s.to <= source.len() as u64));
    }
}

#[path = "../../markdown/tests/common/mod.rs"]
mod native;

#[test]
fn concealed_markdown_guides_new_rows_in_the_same_frame() {
    let name = "concealed_markdown_guides_new_rows_in_the_same_frame";
    if native::parent(name) {
        return;
    }
    let rig = Rig::new("indent-conceal");
    let source = b"plain\n  **word**\n  next\n";
    rig.file("one.md", source);
    native::native(&rig);
    let host = rig.utilities();
    for (name, plugin) in [
        ("markdown", reovim_plugin_markdown::boot()),
        ("indent", reovim_plugin_indent::boot()),
    ] {
        host.load(name, plugin.module, plugin.drivers).unwrap();
    }
    let editor = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("one.md"), None).unwrap();
    native::settled(&mut tui);
    typed(&mut tui, ":set noscrollbar wrap sw=2<CR>");
    let shown = tui.frame(8, 4).unwrap();
    assert_eq!(shown.lines[..3], ["plain", "│ word", "│ next"]);
    let current = facts(&host, NONE).unwrap();
    assert!(current.segments.iter().any(|s| s.line == 2));
    assert_eq!(ops::bytes(&host.own(), current.over).unwrap(), source);
}
