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
    let rig = Rig::new(name);
    rig.file("one", text);
    let host = rig.utilities();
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
    assert_eq!(frame(&mut tui).cursor, (1, 0));
    typed(&mut tui, "gjgk");
    assert_eq!(editor.position(), (0, 80));
    typed(&mut tui, "gg0:set nu<CR>gj");
    assert_eq!(editor.position(), (0, 76));
    assert_eq!(frame(&mut tui).lines[1], format!("    {}", "a".repeat(76)));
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
        tui.frame(10, 6).unwrap().lines[..2],
        ["one two ", "three four"]
    );
    typed(&mut tui, ":set nolinebreak<CR>");
    assert_eq!(
        tui.frame(10, 6).unwrap().lines[..2],
        ["one two th", "ree four"]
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
    assert_eq!(frame(&mut tui).cursor, (1, 0));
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
            .any(|run| run.style == style && run.from == 0 && run.to == 1)
    );
}

#[test]
fn logical_motion_uses_new_source_column_after_a_screen_motion() {
    let source = format!("{}\n{}\n", "a".repeat(300), "b".repeat(300));
    let (_rig, _host, editor, mut tui) =
        scene("row-source-intent", source.as_bytes());
    typed(&mut tui, ":set wrap<CR>gjj");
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
    assert_eq!(editor.position(), (0, 170));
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
    assert_eq!(frame(&mut tui).cursor, (1, 1));
}
