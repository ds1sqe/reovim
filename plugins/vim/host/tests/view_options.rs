//! View options through the public owner, layout ABI and drawer.

use reovim_client::Host;
use reovim_client::dev::{Clip, Table, Want};
use reovim_client_api::chrome::view_options;
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, walk::ROOT};
use std::rc::Rc;

fn scene(name: &str, text: &[u8]) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    scene_with(name, text, Rig::utilities)
}

fn scene_with(
    name: &str,
    text: &[u8],
    open: fn(&Rig) -> Rc<Host>,
) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("one", text);
    let host = open(&rig);
    let editor = Editor::new();
    let vim = editor.clone();
    let table: Table = Box::new(move |want| match want {
        Want::Cell => Some(("vim".into(), vim.booted())),
        Want::Container => {
            Some(("explorer".into(), reovim_plugin_explorer::boot()))
        }
        Want::Named(_) => None,
    });
    let tui =
        opened(&host, table, Clip::none(), "", Some("one"), None).unwrap();
    (rig, host, editor, tui)
}

fn snapshot(host: &Host) -> view_options::Values {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/vim/options").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let values = view_options::Call(&mut ctx, h).snapshot().unwrap();
    ops::close(ctx, h).unwrap();
    values
}

#[test]
fn wrap_and_screen_motion_share_width_and_gutter() {
    let text = format!("{}\nsecond\n", "a".repeat(300));
    let (_rig, _host, editor, mut tui) = scene("wrap-motion", text.as_bytes());
    typed(&mut tui, ":set wrap<CR>");
    assert_eq!(tui.frame(80, 24).unwrap().lines[0], "a".repeat(80));
    typed(&mut tui, "gj");
    assert_eq!(editor.position(), (0, 80));
    assert_eq!(frame(&mut tui).cursor, (1, 1));
    typed(&mut tui, "gjgk");
    assert_eq!(editor.position(), (0, 80));
    typed(&mut tui, "gg0:set nu<CR>gj");
    assert_eq!(editor.position(), (0, 76));
    assert_eq!(frame(&mut tui).lines[1], format!("  ↪ {}", "a".repeat(76)));
    assert_eq!(frame(&mut tui).cursor, (1, 4));
    typed(&mut tui, "gg0:set nowrap<CR>gj");
    assert_eq!(editor.position(), (1, 0));
}

#[test]
fn linebreak_prefers_whitespace_and_resizes() {
    let (_rig, _host, _editor, mut tui) =
        scene("linebreak", b"one two three four\n");
    typed(&mut tui, ":set wrap linebreak<CR>");
    assert_eq!(
        tui.frame(10, 6).unwrap().lines[..3],
        ["one two ", "↪three ", "↪four"]
    );
    typed(&mut tui, ":set nolinebreak<CR>");
    assert_eq!(
        tui.frame(10, 6).unwrap().lines[..2],
        ["one two th", "↪ree four"]
    );
}

#[test]
fn blanks_toggle_without_changing_source_and_trail_wins() {
    let (_rig, host, _editor, mut tui) = scene("blank-glyphs", b"a b  \n\tx\n");
    typed(&mut tui, ":set list listchars=space:.,trail:!,tab:>-,eol:$<CR>");
    assert_eq!(frame(&mut tui).lines[..2], ["a.b!!$", ">-------x$"]);
    let values = snapshot(&host);
    assert_eq!(values.listchars.trail.glyph, "!");
    typed(&mut tui, ":set nolist<CR>");
    assert_eq!(frame(&mut tui).lines[..2], ["a b  ", "        x"]);
    typed(&mut tui, ":set list listchars=space:color,trail:none,eol:none<CR>");
    assert!(frame(&mut tui).lines[0].starts_with("a b  "));
    typed(&mut tui, ":set listchars=tab:界<CR>");
    assert_eq!(snapshot(&host).listchars.tab.glyph, ">-");
}

#[test]
fn invalid_values_preserve_typed_snapshot_and_cells() {
    let (_rig, host, _editor, mut tui) = scene("view-values", b"one\n");
    typed(&mut tui, ":set so=3 cc=2,9 cul<CR>");
    assert_eq!(snapshot(&host).scrolloff, 3);
    assert_eq!(snapshot(&host).colorcolumn, [2, 9]);
    assert!(snapshot(&host).cursorline);
    for invalid in ["so=4294967296", "cc=0", "cc=2,2", "listchars=tab:abc"] {
        typed(&mut tui, &format!(":set {invalid}<CR>"));
    }
    assert_eq!(snapshot(&host).scrolloff, 3);
    assert_eq!(snapshot(&host).colorcolumn, [2, 9]);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/options/scrolloff").unwrap();
    assert_eq!(ops::bytes(&ctx, rd).unwrap(), b"3\n");
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/options/listchars").unwrap();
    let blanks: view_options::Listchars =
        reovim_sdk::decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    assert_eq!(blanks.tab.glyph, ">-");
}

#[test]
fn screen_motion_preserves_operator_kind_and_utf8() {
    let text = format!("{}\nnext\n", "界".repeat(90));
    let (_rig, _host, editor, mut tui) =
        scene("wrap-operator", text.as_bytes());
    typed(&mut tui, ":set wrap<CR>dgj");
    assert_eq!(editor.register().unwrap().text, "界".repeat(40));
    assert_eq!(editor.register().unwrap().kind, reovim_plugin_vim::Kind::Char);
    typed(&mut tui, "u0vgj");
    assert_eq!(editor.position(), (0, 40));
    assert_eq!(frame(&mut tui).cursor, (1, 1));
}

#[test]
fn cursorline_colorcolumn_and_scrolloff_toggle() {
    let text = "one\n".repeat(40);
    let (_rig, _host, _editor, mut tui) = scene("view-paint", text.as_bytes());
    typed(&mut tui, ":set cursorline colorcolumn=8 scrolloff=2<CR>10G");
    let shown = tui.frame(20, 7).unwrap();
    assert_eq!(shown.cursor.0, 3);
    let current = &shown.runs[usize::from(shown.cursor.0)];
    assert!(
        current.iter().any(|run| run.style
            == reovim_sdk::sgr::look(reovim_sdk::sgr::CURSORLINE))
    );
    assert!(
        current.iter().any(|run| run.style
            == reovim_sdk::sgr::look(reovim_sdk::sgr::COLORCOLUMN))
    );
    typed(&mut tui, ":set nocursorline colorcolumn= scrolloff=0<CR>");
    assert!(tui.frame(20, 7).unwrap().runs[..6].iter().all(Vec::is_empty));
}

#[test]
fn layout_refuses_plugin_binding_and_stale_revision() {
    use reovim_client_api::{chrome::rows, window};
    use reovim_kernel_interface::{Error, Module, Rd};
    struct Intruder;
    impl Module for Intruder {
        fn start(&self, _: &dyn Calls, _: Rd) -> Result<(), Error> {
            Ok(())
        }
    }
    let (_rig, host, _editor, mut tui) = scene("layout-access", b"one\n");
    frame(&mut tui);
    assert_eq!(host.unload("tui-rows"), Err(Error::Denied));
    let id = host.load("intruder", Rc::new(Intruder), vec![]).unwrap();
    let plugin = host.calls(id);
    let zero = cell::resolve(&plugin, ROOT, "/self/dev/windows/0").unwrap();
    let h = plugin.open(zero, Rights::WRITE).unwrap();
    let mut ctx: &dyn Calls = &plugin;
    assert_eq!(window::Call(&mut ctx, h).layout(Rd(0)), Err(Error::Denied));
    ops::close(&plugin, h).unwrap();
    let own = host.own();
    let h = own.open(zero, Rights::WRITE).unwrap();
    let mut ctx: &dyn Calls = &own;
    assert_eq!(window::Call(&mut ctx, h).layout(Rd(0)), Err(Error::Busy));
    ops::close(&own, h).unwrap();
    let current = cell::resolve(&own, zero, "current").unwrap();
    let view: window::View =
        reovim_sdk::decode(&ops::bytes(&own, current).unwrap()).unwrap();
    let layout = cell::resolve(&own, zero, "layout").unwrap();
    let h = own.open(layout, Rights::READ).unwrap();
    assert_eq!(
        rows::Call(&mut ctx, h).advance(rows::Move {
            over: view.over,
            head: u64::MAX,
            at: 0,
            delta: 1,
            want: vec![0],
        }),
        Err(Error::Stale)
    );
    ops::close(&own, h).unwrap();
}

#[test]
fn colorcolumn_uses_source_columns_across_wrap_rows() {
    let source = format!("{}\n", "a".repeat(100));
    let (_rig, _host, _editor, mut tui) =
        scene("wrap-color", source.as_bytes());
    typed(&mut tui, ":set wrap colorcolumn=81<CR>");
    let shown = frame(&mut tui);
    let style = reovim_sdk::sgr::look(reovim_sdk::sgr::COLORCOLUMN);
    assert!(shown.runs[0].iter().all(|run| run.style != style));
    assert!(
        shown.runs[1]
            .iter()
            .any(|run| run.style == style && run.from == 3 && run.to == 4)
    );
}

#[test]
fn logical_motion_uses_new_source_column_after_a_screen_motion() {
    let source = format!("{}\n{}\n", "a".repeat(300), "b".repeat(300));
    let (_rig, _host, editor, mut tui) =
        scene("row-source-intent", source.as_bytes());
    typed(&mut tui, ":set wrap showbreak= nobreakindent<CR>gjj");
    assert_eq!(editor.position(), (1, 80));
    typed(&mut tui, "gg0gjAq<Esc>gj");
    assert_eq!(editor.position(), (1, 60));
}

#[test]
fn resize_and_gutter_changes_infer_the_new_screen_column() {
    let source = format!("{}\nnext\n", "a".repeat(300));
    let (_rig, _host, editor, mut tui) = scene("row-resize", source.as_bytes());
    typed(&mut tui, ":set wrap<CR>gj");
    assert_eq!(editor.position(), (0, 80));
    tui.frame(90, 24).unwrap();
    typed(&mut tui, "gj");
    assert_eq!(editor.position(), (0, 169));
    typed(&mut tui, "gg0gj:set nu<CR>gj");
    assert_eq!(editor.position(), (0, 176));
}

#[test]
fn signcolumn_has_owned_values_and_reserves_space_without_marks() {
    let (_rig, host, _editor, mut tui) = scene("signcolumn", b"one\ntwo\n");
    typed(&mut tui, ":set signcolumn=yes<CR>");
    assert_eq!(snapshot(&host).signcolumn, "yes");
    assert_eq!(tui.frame(12, 6).unwrap().lines[..2], [" one", " two"]);
    typed(&mut tui, ":set nu<CR>");
    assert_eq!(tui.frame(12, 6).unwrap().lines[0], "   1 one");
    typed(&mut tui, ":set signcolumn=no<CR>");
    assert_eq!(tui.frame(12, 6).unwrap().lines[0], "  1 one");
    typed(&mut tui, ":set signcolumn=invalid<CR>");
    assert_eq!(snapshot(&host).signcolumn, "no");
    typed(&mut tui, ":set nonu signcolumn=auto<CR>");
    assert_eq!(tui.frame(12, 6).unwrap().lines[0], "one");
}

#[test]
fn wrapped_screen_motion_uses_the_drawn_sign_column() {
    let text = format!("{}\nsecond\n", "a".repeat(300));
    let (_rig, _host, editor, mut tui) = scene("sign-wrap", text.as_bytes());
    typed(&mut tui, ":set wrap signcolumn=yes<CR>");
    let first = tui.frame(80, 24).unwrap();
    assert_eq!(first.lines[0], format!(" {}", "a".repeat(79)));
    typed(&mut tui, "gj");
    assert_eq!(editor.position(), (0, 79));
    assert_eq!(frame(&mut tui).cursor, (1, 2));
}

fn competing_signs(host: &Host) {
    use reovim_client_api::looks::Sign;
    use reovim_sdk::sgr;
    for (name, glyph, priority) in
        [("low-sign", "+", 10), ("high-sign", "H", 100)]
    {
        reovim_rig::looks::signs(
            host,
            name,
            vec![Sign {
                until: 0,
                line: 1,
                glyph: glyph.into(),
                look: sgr::GREEN,
                priority,
            }],
        )
        .unwrap();
    }
}

#[test]
fn sign_number_mode_keeps_unmarked_labels_and_source_gutter_hits() {
    let (_rig, host, editor, mut tui) =
        scene("sign-number", b"one\ntwo\nthree\n");
    competing_signs(&host);
    for (mode, numbered, plain) in [
        ("yes", "H  2 two", "Htwo"),
        ("auto", "H  2 two", "Htwo"),
        ("no", "  2 two", "two"),
        ("number", " H  two", "Htwo"),
    ] {
        typed(&mut tui, &format!(":set nu signcolumn={mode}<CR>"));
        let shown = tui.frame(20, 8).unwrap();
        assert_eq!(shown.lines[1], numbered, "{mode}");
        assert!(shown.lines[0].ends_with("1 one"), "{mode}");
        typed(&mut tui, ":set nonu<CR>");
        assert_eq!(tui.frame(20, 8).unwrap().lines[1], plain, "{mode}");
    }
    for options in ["nu", "rnu", "nu rnu"] {
        typed(&mut tui, &format!(":set {options} scl=number<CR>"));
        let shown = tui.frame(20, 8).unwrap();
        assert_eq!(shown.lines[1], " H  two");
        assert!(shown.lines[2].ends_with("three"));
    }
    for options in ["signcolumn=yes", "signcolumn=number"] {
        typed(&mut tui, &format!(":set nu {options}<CR>2G$"));
        tui.frame(20, 8).unwrap();
        tui.pointer(reovim_client_api::windows::pointer::Event {
            seq: 0,
            when: 0,
            source: reovim_client_api::NONE,
            window: reovim_client_api::NONE,
            mapping: 0,
            row: 1,
            col: 1,
            action: 1,
            button: 1,
            modifiers: 0,
            dy: 0,
            dx: 0,
            host_momentum: false,
        })
        .unwrap();
        tui.tick().unwrap();
        assert_eq!(editor.position(), (1, 0), "{options}");
    }
    typed(&mut tui, ":set scl=number<CR>:set scl?<CR>");
    assert!(reovim_rig::said(&mut tui).contains("signcolumn: number"));
    typed(&mut tui, ":set scl&<CR>");
    assert_eq!(snapshot(&host).signcolumn, "auto");
    let rd = cell::resolve(&host.own(), ROOT, "/self/vim/options/signcolumn")
        .unwrap();
    assert_eq!(ops::bytes(&host.own(), rd).unwrap(), b"auto\n");
}

#[test]
fn sign_number_wrap_and_one_column_keep_text_and_cursor_geometry() {
    let text = format!("{}\nsecond\n", "a".repeat(100));
    let (_rig, host, editor, mut tui) =
        scene("sign-number-wrap", text.as_bytes());
    competing_signs(&host);
    typed(&mut tui, ":set nu wrap scl=number<CR>");
    let shown = tui.frame(12, 8).unwrap();
    assert_eq!(shown.lines[0], format!("  1 {}", "a".repeat(8)));
    assert_eq!(shown.lines[1], format!("  ↪ {}", "a".repeat(8)));
    typed(&mut tui, "gj");
    assert_eq!(editor.position(), (0, 8));
    assert_eq!(tui.frame(12, 8).unwrap().cursor, (1, 4));
    for mode in ["yes", "auto", "no", "number"] {
        typed(&mut tui, &format!(":set scl={mode}<CR>gg0"));
        let tiny = tui.frame(1, 6).unwrap();
        assert_eq!(tiny.lines[0], "a");
        assert_eq!(tiny.cursor, (0, 0));
    }
}

#[path = "view_options/virtuals.rs"]
mod virtuals;

#[test]
fn tabstop_and_shiftwidth_change_paint_motion_and_saved_source_together() {
    let source = b"\talpha\n0123456789\n";
    let (rig, host, editor, mut tui) = scene("tab-settings", source);
    typed(&mut tui, ":set ts=4 sw=2<CR>gg0");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].starts_with("    alpha"));
    assert_eq!(shown.cursor, (0, 3));
    typed(&mut tui, "j");
    assert_eq!(editor.position(), (1, 3));
    typed(&mut tui, "gg0>>");
    assert_eq!(editor.text(), "\t  alpha\n0123456789\n");
    assert!(frame(&mut tui).lines[0].starts_with("      alpha"));
    typed(&mut tui, "u:w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("one"), source);
}

#[test]
fn different_window_tabstops_have_independent_cursor_and_pointer_geometry() {
    let (_rig, host, editor, mut tui) = scene("tab-pointer", b"\talpha\n");
    typed(&mut tui, ":set ts=4<CR><C-w>v:set ts=8<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines[0].contains("        alpha"));
    assert!(shown.lines[0].contains("    alpha"));
    let own = host.own();
    for (id, cells) in [(0, 4), (1, 8)] {
        let path = format!("/self/dev/windows/{id}/layout");
        let rd = cell::resolve(&own, ROOT, &path).unwrap();
        let h = own.open(rd, Rights::READ).unwrap();
        let mut calls: &dyn Calls = &own;
        let mut map =
            reovim_client_api::windows::pointer_rows::Call(&mut calls, h);
        let stamp = map.metrics().unwrap().stamp;
        let hit = map
            .hit(reovim_client_api::windows::pointer_rows::Hit {
                stamp: stamp.clone(),
                row: 0,
                col: cells,
            })
            .unwrap();
        assert_eq!(hit.cursor, 1);
        let tab = map
            .hit(reovim_client_api::windows::pointer_rows::Hit {
                stamp,
                row: 0,
                col: cells - 1,
            })
            .unwrap();
        assert_eq!(tab.cursor, 0);
        ops::close(&own, h).unwrap();
    }
    assert_eq!(editor.text(), "\talpha\n");
}

#[test]
fn prose_options_follow_the_file_until_the_window_sets_each_one() {
    let (rig, host, editor, mut tui) = scene("prose-stays", b"start\n");
    for name in ["first.md", "COMMIT_EDITMSG", "code.rs", "second.md"] {
        rig.file(name, name.as_bytes());
    }
    for (name, wrap) in
        [("first.md", true), ("code.rs", false), ("COMMIT_EDITMSG", true)]
    {
        typed(&mut tui, &format!(":e {name}<CR>"));
        reovim_rig::finish_write(&host, &mut tui);
        let shown = frame(&mut tui);
        assert_eq!(editor.text(), name, "{:?}", shown.status);
        let opts = snapshot(&host);
        assert_eq!((opts.wrap, opts.break_words), (wrap, wrap), "{name}");
    }
    typed(&mut tui, ":e first.md<CR>:set nowrap<CR>:e second.md<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(editor.text(), "second.md");
    let opts = snapshot(&host);
    assert_eq!((opts.wrap, opts.break_words), (false, true));
    typed(&mut tui, "<Space>tw:e code.rs<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(editor.text(), "code.rs");
    let opts = snapshot(&host);
    assert_eq!((opts.wrap, opts.break_words), (true, false));
}

#[test]
fn prose_continuations_align_and_the_cursor_lands_on_source() {
    for (source, column) in [
        ("  abc def ghi", 2),
        ("- abc def ghi", 2),
        ("* abc def ghi", 2),
        ("> abc def ghi", 2),
        ("  1. abc def ghi", 5),
        ("> > - abc def ghi", 6),
        ("\tabc def ghi", 4),
    ] {
        let (_rig, _, editor, mut tui) = scene("prose-rows", source.as_bytes());
        typed(&mut tui, ":set wrap linebreak ts=4 noindentguides<CR>");
        let width = column + 5;
        let f = tui.frame(width, 8).unwrap();
        let indent = " ".repeat(usize::from(column - 1));
        assert_eq!(f.lines[1], format!("↪{indent}def "), "{source}");
        assert!(f.runs[1].iter().any(|r| r.from == 0
            && r.to == "↪".len() as u64
            && r.style == reovim_sdk::look::DIM));
        let opening = editor.position();
        typed(&mut tui, "gj");
        assert_eq!(editor.position(), (0, source.find("def").unwrap()));
        assert_eq!(tui.frame(width, 8).unwrap().cursor, (1, column));
        typed(&mut tui, "gk");
        assert_eq!(editor.position(), opening);
    }
}

#[test]
fn prose_marker_moves_to_the_number_column_or_can_be_cleared() {
    let (_rig, _, _, mut tui) = scene("prose-mark", b"- abc def ghi");
    typed(&mut tui, ":set wrap linebreak number<CR>");
    let f = tui.frame(11, 8).unwrap();
    assert_eq!(f.lines[1], "  ↪   def ");
    typed(&mut tui, ":set showbreak= nonumber<CR>");
    assert_eq!(tui.frame(7, 8).unwrap().lines[1], "  def ");
    typed(&mut tui, ":set nobreakindent<CR>");
    assert_eq!(tui.frame(7, 8).unwrap().lines[1], "def ghi");
}

#[path = "view_options/overflow.rs"]
mod overflow;
