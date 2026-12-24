//! Marker fold snapshots and shared projection through a real Vim Host.

use reovim_client::{Host, dev};
use reovim_client_api::{
    chrome::regions,
    folds, window,
    windows::{pointer, pointer_rows},
};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, finish_write, frame, lines, opened, said, typed};
use reovim_sdk::{cell, decode, ops, sgr, walk::ROOT};
use std::rc::Rc;

#[path = "folds/indent.rs"]
mod indent;
#[path = "folds/syntax.rs"]
mod syntax;

const SOURCE: &str = "head {{{\ninside\nend }}}\ntail\nlast\n";

fn scene(name: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    scene_text(name, SOURCE)
}

fn scene_text(name: &str, text: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("one", text.as_bytes());
    let host = Rc::new(Host::over(rig.client(), || 1));
    reovim_client::bin::boot(&host, reovim_client::Rvm::none()).unwrap();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let booted = reovim_module_coreutils::boot("");
    host.load("coreutils", booted.module, booted.drivers).unwrap();
    let editor = Editor::new();
    let vim = editor.clone();
    let table: dev::Table =
        Box::new(move |_| Some(("vim".into(), vim.booted())));
    let tui =
        opened(&host, table, dev::Clip::none(), "", Some("one"), None).unwrap();
    (rig, host, editor, tui)
}

fn window(host: &Host, number: u64) -> Rd {
    cell::resolve(&host.own(), ROOT, &format!("/self/dev/windows/{number}"))
        .unwrap()
}

fn provider(host: &Host, window: Rd) -> Rd {
    let ctx = host.own();
    let context: regions::Context = decode(
        &ops::bytes(&ctx, cell::resolve(&ctx, window, "context").unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_ne!(context.folds, reovim_client_api::NONE);
    context.folds
}

fn revision(host: &Host, window: Rd) -> folds::Revision {
    let ctx = host.own();
    let h = ctx.open(provider(host, window), Rights::READ).unwrap();
    let result = folds::Call(&mut (&ctx as &dyn Calls), h).revision().unwrap();
    ops::close(&ctx, h).unwrap();
    result
}

fn query(
    host: &Host,
    window: Rd,
    revision: &folds::Revision,
    from: u64,
    to: u64,
) -> Result<Vec<folds::Closed>, Error> {
    let ctx = host.own();
    let h = ctx.open(provider(host, window), Rights::READ)?;
    let result =
        folds::Call(&mut (&ctx as &dyn Calls), h).closed(folds::Query {
            over: revision.over,
            head: revision.head,
            generation: revision.generation,
            from,
            to,
        });
    ops::close(&ctx, h)?;
    result
}

#[test]
fn closed_snapshot_is_fenced_and_includes_a_header_above_the_viewport() {
    let (_rig, host, editor, mut tui) = scene("fold-snapshot");
    let zero = window(&host, 0);
    let open = revision(&host, zero);
    assert_eq!(query(&host, zero, &open, 0, SOURCE.len() as u64), Ok(vec![]));
    typed(&mut tui, "jzc");
    let closed = revision(&host, zero);
    assert!(closed.generation > open.generation);
    assert_eq!(closed.head, open.head);
    let end = SOURCE.find("tail").unwrap() as u64;
    let before = host.wire().link().messages;
    assert_eq!(
        query(&host, zero, &closed, 12, 14),
        Ok(vec![folds::Closed { from: 0, to: end, line: 0, lines: 3 },])
    );
    assert_eq!(query(&host, zero, &open, 0, end), Err(Error::Stale));
    assert_eq!(
        host.wire().link().messages,
        before,
        "fold snapshots read no source or wire state"
    );
    assert_eq!(query(&host, zero, &closed, end, 0), Err(Error::Invalid));
    assert_eq!(query(&host, zero, &closed, 0, 1000), Err(Error::Invalid));
    let shown = frame(&mut tui);
    assert!(shown.lines[0].starts_with("+--3 lines: head"));
    assert!(shown.lines[1].starts_with("tail"));
    assert!(shown.runs[0].iter().all(|r| r.style == sgr::look(sgr::FOLDED)));
    assert_eq!(shown.cursor, (0, 0));
    assert_eq!(editor.text(), SOURCE);
}

#[test]
fn screen_motion_click_and_scrollbar_share_the_folded_row() {
    let (_rig, host, _editor, mut tui) = scene("fold-mapping");
    typed(&mut tui, "zc");
    frame(&mut tui);
    let ctx = host.own();
    let zero = window(&host, 0);
    let layout = cell::resolve(&ctx, zero, "layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut map = pointer_rows::Call(&mut calls, h);
    let metrics = map.metrics().unwrap();
    assert_eq!(metrics.total, 5);
    assert_eq!(metrics.visible, 5);
    let hit = map
        .hit(pointer_rows::Hit {
            stamp: metrics.stamp.clone(),
            row: 0,
            col: 15,
        })
        .unwrap();
    assert_eq!(hit.cursor, 0);
    let sought = map
        .seek(pointer_rows::Seek { stamp: metrics.stamp.clone(), row: 1 })
        .unwrap();
    assert_eq!(sought.top, 0);
    let scrolled = map
        .scroll(pointer_rows::Scroll { stamp: metrics.stamp.clone(), delta: 1 })
        .unwrap();
    assert_eq!(scrolled.top, SOURCE.find("tail").unwrap() as u64);
    assert_eq!(scrolled.cursor, scrolled.top);
    ops::close(&ctx, h).unwrap();
    typed(&mut tui, "gj");
    let current = cell::resolve(&ctx, zero, "current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    assert_eq!(view.cursor, SOURCE.find("tail").unwrap() as u64);
    typed(&mut tui, "gkzo");
    let h = ctx.open(layout, Rights::READ).unwrap();
    assert_eq!(
        pointer_rows::Call(&mut (&ctx as &dyn Calls), h)
            .hit(pointer_rows::Hit { stamp: metrics.stamp, row: 0, col: 0 }),
        Err(Error::Stale)
    );
    ops::close(&ctx, h).unwrap();
}

#[test]
fn one_split_closes_independently_and_reopening_preserves_source() {
    let (_rig, host, editor, mut tui) = scene("fold-split");
    typed(&mut tui, "<C-w>vzc");
    let first = window(&host, 0);
    let second = window(&host, 1);
    assert_eq!(query(&host, first, &revision(&host, first), 0, 30), Ok(vec![]));
    assert_ne!(
        query(&host, second, &revision(&host, second), 0, 30).unwrap(),
        []
    );
    let shown = frame(&mut tui);
    assert!(shown.lines.iter().any(|line| line.contains("+--3 lines: head")));
    assert!(shown.lines.iter().any(|line| line.contains("inside")));
    typed(&mut tui, "zo");
    assert_eq!(
        query(&host, second, &revision(&host, second), 0, 30),
        Ok(vec![])
    );
    assert_eq!(editor.text(), SOURCE);
}

#[test]
fn save_and_real_undo_preserve_bytes_and_do_not_restore_destroyed_folds() {
    let (rig, host, editor, mut tui) = scene("fold-save-undo");
    typed(&mut tui, "zc:w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("one"), SOURCE.as_bytes());
    typed(&mut tui, "ggdd");
    let zero = window(&host, 0);
    let changed = revision(&host, zero);
    assert_eq!(
        query(&host, zero, &changed, 0, editor.text().len() as u64),
        Ok(vec![])
    );
    typed(&mut tui, "u");
    let restored = revision(&host, zero);
    assert_eq!(editor.text(), SOURCE);
    assert_eq!(
        query(&host, zero, &restored, 0, SOURCE.len() as u64),
        Ok(vec![])
    );
    assert!(restored.generation > changed.generation);
    assert_eq!(rig.disk("one"), SOURCE.as_bytes());
}

#[test]
fn buffer_switch_remembers_only_the_originating_windows_closed_state() {
    let (rig, host, _editor, mut tui) = scene("fold-buffer-switch");
    rig.file("two", b"other {{{\nbody\nend }}}\n");
    typed(&mut tui, "zc:edit two<CR>");
    let zero = window(&host, 0);
    let other = revision(&host, zero);
    assert_eq!(query(&host, zero, &other, 0, 20), Ok(vec![]));
    typed(&mut tui, ":edit one<CR>");
    let restored = revision(&host, zero);
    assert!(restored.generation > other.generation);
    assert_eq!(query(&host, zero, &restored, 0, 20).unwrap()[0].lines, 3);
    assert!(frame(&mut tui).lines[0].starts_with("+--3 lines: head"));
}

#[test]
fn a_wrapped_fold_at_eof_and_a_small_viewport_keep_one_source_destination() {
    let text = "before\nheader with a very long name {{{\nbody\nlast }}}";
    let (_rig, host, _editor, mut tui) = scene_text("fold-eof-wrap", text);
    typed(&mut tui, ":set wrap<CR>jzc");
    let shown = tui.frame(12, 4).unwrap();
    assert!(shown.lines.iter().any(|line| line.starts_with("+--3 lines:")));
    assert!(shown.lines.iter().all(|line| !line.contains("body")));
    typed(&mut tui, "gj");
    let ctx = host.own();
    let current = cell::resolve(&ctx, window(&host, 0), "current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    assert_eq!(view.cursor, text.find("header").unwrap() as u64);
    typed(&mut tui, "zo");
    assert!(frame(&mut tui).lines.iter().any(|line| line.contains("body")));
}

fn packet(action: u8, dy: i64) -> pointer::Event {
    pointer::Event {
        seq: 0,
        when: 0,
        source: reovim_client_api::NONE,
        window: reovim_client_api::NONE,
        mapping: 0,
        row: 0,
        col: 5,
        action,
        button: u8::from(action == 1),
        modifiers: 0,
        dy,
        dx: 0,
        host_momentum: false,
    }
}

#[test]
fn half_page_wheel_and_real_click_use_the_same_folded_projection() {
    let text = format!("{SOURCE}{}", "more\n".repeat(40));
    let (_rig, host, editor, mut tui) = scene_text("fold-input", &text);
    typed(&mut tui, "zc");
    tui.frame(24, 8).unwrap();
    typed(&mut tui, "<C-d>");
    let ctx = host.own();
    let current = cell::resolve(&ctx, window(&host, 0), "current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    assert!(view.cursor >= text.find("tail").unwrap() as u64);
    tui.frame(24, 8).unwrap();
    tui.pointer(packet(3, -100)).unwrap();
    tui.tick().unwrap();
    let shown = tui.frame(24, 8).unwrap();
    assert!(shown.lines[0].starts_with("+--3 lines: head"));
    tui.pointer(packet(1, 0)).unwrap();
    tui.tick().unwrap();
    assert_eq!(editor.position(), (0, 0));
    assert_eq!(editor.text(), text);
}

#[test]
fn a_click_below_the_text_takes_its_last_line() {
    let (_rig, _host, editor, mut tui) =
        scene_text("click-below", "abc\nlonger line\n");
    tui.frame(24, 8).unwrap();
    for (row, col, column) in [(4, 5, 5), (2, 0, 0), (5, 20, 10)] {
        typed(&mut tui, "gg0");
        tui.frame(24, 8).unwrap();
        let below = packet(1, 0);
        tui.pointer(pointer::Event { row, col, ..below }).unwrap();
        tui.tick().unwrap();
        assert_eq!(editor.position(), (1, column), "{row} {col}");
    }
    typed(&mut tui, "gg0i<Del><Esc>j<Del>");
    assert_eq!(editor.text(), "bc\nonger line\n");
}

#[test]
fn a_non_buffer_overlay_does_not_use_the_editors_closed_fold_snapshot() {
    let (_rig, host, editor, mut tui) = scene("fold-overlay");
    typed(&mut tui, "zc");
    let ctx = host.own();
    let zero = window(&host, 0);
    let h = ctx.open(zero, Rights::WRITE).unwrap();
    window::Call(&mut (&ctx as &dyn Calls), h)
        .paint("OVERLAY\nboard".into())
        .unwrap();
    tui.tick().unwrap();
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[0], "OVERLAY");
    assert_eq!(shown.lines[1], "board");
    assert_eq!(editor.text(), SOURCE);
    window::Call(&mut (&ctx as &dyn Calls), h).clear().unwrap();
    ops::close(&ctx, h).unwrap();
    tui.tick().unwrap();
    assert!(frame(&mut tui).lines[0].starts_with("+--3 lines: head"));
    assert_eq!(
        query(&host, zero, &revision(&host, zero), 0, 20).unwrap()[0].lines,
        3
    );
}

fn batch(host: &Host, tui: &mut Tui, keys: &str) -> reovim_client_tui::Step {
    let ctx = host.own();
    let input = cell::resolve(&ctx, ROOT, "/self/dev/input/keyboard").unwrap();
    let bytes = reovim_client_api::notation::keys(keys)
        .unwrap()
        .iter()
        .flat_map(|key| key.code().to_le_bytes())
        .collect();
    ops::put(&ctx, input, bytes).unwrap();
    tui.tick().unwrap()
}

#[test]
fn queued_close_and_open_motions_use_the_new_fold_state_in_one_batch() {
    let (_rig, host, editor, mut tui) = scene("fold-batch-lines");
    batch(&host, &mut tui, "zcj");
    assert_eq!(editor.position(), (3, 0));
    typed(&mut tui, "gg");
    batch(&host, &mut tui, "zoj");
    assert_eq!(editor.position(), (1, 0));
    typed(&mut tui, "gg");
    batch(&host, &mut tui, "zcgj");
    assert_eq!(editor.position(), (3, 0));
    assert_eq!(editor.text(), SOURCE);
}

#[test]
fn a_queued_half_page_after_close_matches_prepared_folded_geometry() {
    let (_rig, host, editor, mut tui) = scene("fold-batch-page");
    let (_other, reference, expected, mut ready) = scene("fold-ready-page");
    tui.frame(24, 8).unwrap();
    ready.frame(24, 8).unwrap();
    assert_eq!(
        batch(&reference, &mut ready, "zc"),
        reovim_client_tui::Step::Changed
    );
    ready.frame(24, 8).unwrap();
    batch(&reference, &mut ready, "<C-d>");
    let changed = batch(&host, &mut tui, "zc<C-d>");
    assert_eq!(changed, reovim_client_tui::Step::Changed);
    assert!(editor.waiting());
    tui.frame(24, 8).unwrap();
    tui.tick().unwrap();
    assert!(!editor.waiting());
    assert_eq!(editor.position(), expected.position());
    assert_eq!(editor.position(), (4, 0));
    typed(&mut tui, "ggzo");
    tui.frame(24, 8).unwrap();
    assert_eq!(
        batch(&host, &mut tui, "zc<C-d>k"),
        reovim_client_tui::Step::Changed
    );
    assert!(editor.waiting());
    tui.frame(24, 8).unwrap();
    tui.tick().unwrap();
    assert!(!editor.waiting());
    assert_eq!(editor.position(), (3, 0));
    assert_eq!(editor.text(), SOURCE);
}

const NESTED: &str = concat!(
    "outer {{{\ninner {{{\ndeep {{{\nbody\ndeep end }}}\n",
    "inner end }}}\nouter end }}}\ntail\n",
);

#[test]
fn fold_column_shares_nested_glyph_geometry_with_exact_pointer_targets() {
    let (_rig, host, editor, mut tui) = scene_text("fold-column", NESTED);
    typed(&mut tui, ":set fdc=3 nu scl=yes<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].starts_with("-     1 outer"));
    assert!(shown.lines[1].starts_with("│-    2 inner"));
    assert!(shown.lines[2].starts_with("││-   3 deep"));
    assert!(shown.lines[3].starts_with("│││   4 body"));
    assert_eq!(shown.runs[0][0].style, sgr::look(sgr::FOLD_COLUMN));
    let ctx = host.own();
    let zero = window(&host, 0);
    let layout = cell::resolve(&ctx, zero, "layout").unwrap();
    let h = ctx.open(layout, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut map = pointer_rows::Call(&mut calls, h);
    let stamp = map.metrics().unwrap().stamp;
    let target = map
        .fold(pointer_rows::Hit { stamp: stamp.clone(), row: 2, col: 2 })
        .unwrap();
    assert_eq!(target.line, 2);
    assert_eq!(
        map.fold(pointer_rows::Hit { stamp: stamp.clone(), row: 2, col: 0 }),
        Err(Error::Unsupported)
    );
    let mut click = packet(1, 0);
    click.row = 2;
    click.col = 2;
    tui.pointer(click.clone()).unwrap();
    tui.tick().unwrap();
    let closed = frame(&mut tui);
    assert!(closed.lines[2].starts_with("││+   3 +--3 lines:"));
    assert_eq!(editor.position(), (2, 0));
    assert_eq!(
        map.fold(pointer_rows::Hit { stamp, row: 2, col: 2 }),
        Err(Error::Stale)
    );
    let fresh = map.metrics().unwrap().stamp;
    let sought = map.seek(pointer_rows::Seek { stamp: fresh, row: 3 }).unwrap();
    assert_eq!(sought.top, target.from);
    tui.pointer(click).unwrap();
    tui.tick().unwrap();
    assert!(frame(&mut tui).lines[2].starts_with("││-   3 deep"));
    assert_eq!(editor.text(), NESTED);
    ops::close(&ctx, h).unwrap();
}

#[test]
fn narrow_fold_columns_keep_the_deepest_visible_start_and_a_text_cell() {
    let (_rig, _host, _editor, mut tui) =
        scene_text("fold-column-small", NESTED);
    typed(&mut tui, ":set fdc=1<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].starts_with("-outer"));
    assert!(shown.lines[1].starts_with("-inner"));
    assert!(shown.lines[2].starts_with("-deep"));
    assert!(shown.lines[3].starts_with("│body"));
    typed(&mut tui, ":set fdc=2<CR>");
    assert!(frame(&mut tui).lines[2].starts_with("│-deep"));
    typed(&mut tui, ":set fdc=9 nu scl=yes wrap<CR>");
    let narrow = tui.frame(4, 8).unwrap();
    assert!(
        narrow.lines.iter().all(|line| line
            .chars()
            .map(reovim_client_api::width)
            .sum::<usize>()
            <= 4)
    );
}

#[test]
fn fold_controls_preserve_single_write_input_order_and_window_options() {
    let (_rig, host, editor, mut tui) = scene("fold-controls-batch");
    batch(&host, &mut tui, "zMj");
    assert_eq!(editor.position(), (3, 0));
    batch(&host, &mut tui, "zRk");
    assert_eq!(editor.position(), (2, 0));
    batch(&host, &mut tui, "zajk");
    assert_eq!(editor.position(), (0, 0));
    typed(&mut tui, "zR:set fdc=2 fdl=0 so=2<CR><C-w>v");
    typed(&mut tui, "zR");
    let ctx = host.own();
    let options = |n| {
        let context: regions::Context = decode(
            &ops::bytes(
                &ctx,
                cell::resolve(&ctx, window(&host, n), "context").unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        let h = ctx.open(context.options, Rights::READ).unwrap();
        let result = reovim_client_api::chrome::view_options::Call(
            &mut (&ctx as &dyn Calls),
            h,
        )
        .snapshot()
        .unwrap();
        ops::close(&ctx, h).unwrap();
        result
    };
    assert_eq!(options(0).foldlevel, 0);
    assert_eq!(options(1).foldlevel, 1);
    assert_eq!(options(0).foldcolumn, 2);
    assert_eq!(options(1).foldcolumn, 2);
    let shown = tui.frame(32, 8).unwrap();
    assert!(shown.lines.iter().any(|line| line.contains("+--3 lines:")));
    assert!(shown.lines.iter().any(|line| line.contains("inside")));
    assert_eq!(editor.text(), SOURCE);
}

#[test]
fn candidate_reads_are_prepared_fenced_and_never_fetch_source() {
    let (_rig, host, _editor, mut tui) = scene_text("fold-candidates", NESTED);
    let ctx = host.own();
    let zero = window(&host, 0);
    let h = ctx.open(provider(&host, zero), Rights::READ).unwrap();
    let mut calls: &dyn Calls = &ctx;
    let mut folds = folds::Call(&mut calls, h);
    let revision = folds.revision().unwrap();
    let query = folds::Query {
        over: revision.over,
        head: revision.head,
        generation: revision.generation,
        from: 35,
        to: 36,
    };
    let before = host.wire().link().messages;
    let found = folds.candidates(query.clone()).unwrap();
    assert_eq!(found.iter().map(|v| v.level).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(found.iter().all(|v| !v.closed));
    assert_eq!(host.wire().link().messages, before);
    typed(&mut tui, "zM");
    assert_eq!(folds.candidates(query), Err(Error::Stale));
    ops::close(&ctx, h).unwrap();
}

#[test]
fn close_all_and_open_all_keep_source_cursor_and_projected_scrolloff() {
    let text =
        format!("{}{NESTED}{}", "before\n".repeat(20), "after\n".repeat(40));
    let (_rig, _host, editor, mut tui) = scene_text("fold-scrolloff", &text);
    typed(&mut tui, ":set so=2 fdc=2<CR>24G");
    tui.frame(32, 8).unwrap();
    assert_eq!(editor.position(), (23, 0));
    typed(&mut tui, "zM");
    let closed = tui.frame(32, 8).unwrap();
    assert_eq!(editor.position(), (23, 0));
    let row = closed
        .lines
        .iter()
        .position(|line| line.contains("+--7 lines: outer"))
        .unwrap();
    assert_eq!(usize::from(closed.cursor.0), row);
    assert!((2..5).contains(&row));
    typed(&mut tui, "zR");
    let open = tui.frame(32, 8).unwrap();
    assert_eq!(editor.position(), (23, 0));
    assert!(open.lines[usize::from(open.cursor.0)].contains("body"));
    assert!((2..5).contains(&usize::from(open.cursor.0)));
    assert_eq!(editor.text(), text);
}

#[test]
fn a_clipped_fold_summary_marks_its_last_cell() {
    let (_rig, _host, _, mut tui) = scene("fold-overflow");
    typed(&mut tui, "zc");
    assert_eq!(tui.frame(8, 8).unwrap().lines[0], "+--3 li›");
    typed(&mut tui, ":set wrap<CR>");
    assert_eq!(tui.frame(8, 8).unwrap().lines[0], "+--3 li›");
}

/// Past what a fold scan takes, the text is drawn, edited and written.
#[test]
fn a_file_too_large_for_folds_is_shown_and_edited() {
    let source = "head {{{\na line of words\nend }}}\n".repeat(530_000);
    assert!(source.len() > 16 << 20);
    let (rig, host, _editor, mut tui) = scene_text("folds-large", &source);
    assert!(lines(&mut tui)[1].starts_with("a line of words"));
    let left_out = "No folds: the text is too large or has too many";
    assert_eq!(said(&mut tui), left_out);
    for method in ["indent", "marker"] {
        typed(&mut tui, &format!(":set foldmethod={method}<CR>jk"));
        assert!(lines(&mut tui)[1].starts_with("a line of words"), "{method}");
    }
    typed(&mut tui, "iX<Esc>GAY<Esc>");
    assert!(lines(&mut tui).iter().any(|line| line.starts_with("end }}}Y")));
    typed(&mut tui, ":w<CR>");
    finish_write(&host, &mut tui);
    let want = format!("X{}Y\n", source.trim_end());
    assert!(rig.disk("one") == want.as_bytes(), "the file");
}
