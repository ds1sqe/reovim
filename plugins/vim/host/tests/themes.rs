//! Runtime theme selection through Vim and the public Client setter.

use reovim_client::{Host, dev};
use reovim_client_api::{chrome::theme, window};
use reovim_client_tui::{Frame, Tui};
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, decode, ops, walk::ROOT};
use std::rc::Rc;

fn scene(name: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("one", b"unchanged\nnext\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let vim = editor.clone();
    let table: dev::Table =
        Box::new(move |_| Some(("vim".into(), vim.booted())));
    let tui =
        opened(&host, table, dev::Clip::none(), "", Some("one"), None).unwrap();
    (rig, host, editor, tui)
}

fn current(host: &Host) -> theme::Theme {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let rd = cell::resolve(ctx, ROOT, "/self/dev/theme").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let value = theme::Call(&mut ctx, h).current().unwrap();
    ops::close(ctx, h).unwrap();
    value
}

fn source(host: &Host) -> Vec<u8> {
    let ctx = host.own();
    let current =
        cell::resolve(&ctx, ROOT, "/self/dev/windows/0/current").unwrap();
    let view: window::View =
        decode(&ops::bytes(&ctx, current).unwrap()).unwrap();
    ops::bytes(&ctx, view.over).unwrap()
}

fn ink(frame: &Frame) -> u64 {
    frame.runs[0].iter().find(|run| run.from == 0).map_or(0, |run| run.style)
}

#[test]
fn a_runtime_switch_recolours_the_next_frame_without_editing_or_moving() {
    let (_rig, host, editor, mut tui) = scene("theme-command");
    let before = frame(&mut tui);
    let position = editor.position();
    typed(&mut tui, ":colorscheme alternate<CR>");
    let alternate = frame(&mut tui);
    assert_eq!(current(&host).name, "alternate", "{}", alternate.status);
    assert_ne!(ink(&alternate), ink(&before));
    assert_eq!(alternate.cursor, before.cursor);
    assert_eq!(editor.position(), position);
    assert_eq!(source(&host), b"unchanged\nnext\n");
    typed(&mut tui, ":colorscheme default<CR>");
    let restored = frame(&mut tui);
    assert_eq!(current(&host).name, "default");
    assert_eq!(ink(&restored), ink(&before));
    assert_eq!(restored.cursor, before.cursor);
}

#[test]
fn an_unknown_scheme_preserves_the_theme_and_reports_the_refusal() {
    let (_rig, host, _editor, mut tui) = scene("theme-refusal");
    typed(&mut tui, ":colorscheme alternate<CR>");
    let accepted = current(&host);
    typed(&mut tui, ":colorscheme missing<CR>");
    assert_eq!(current(&host), accepted);
    let failed = frame(&mut tui);
    assert!(failed.status.contains("E185"), "{}", failed.status);
    assert_eq!(source(&host), b"unchanged\nnext\n");
}

#[test]
fn init_data_and_unknown_meanings_use_the_public_setter_and_message_stream() {
    let (rig, host, _editor, mut tui) = scene("theme-data");
    rig.file(
        "theme.fipe",
        concat!(
            "use client.theme\n",
            "theme.set (theme.at /self/dev/theme) \"custom\" [\n",
            "    theme.Entry { name: \"number\", style: 1 }\n",
            "] []\n",
        )
        .as_bytes(),
    );
    typed(&mut tui, ":source theme.fipe<CR>");
    assert_eq!(current(&host).name, "custom", "{}", frame(&mut tui).status);
    let accepted = current(&host);
    typed(&mut tui, ":options<CR>jx");
    assert_ne!(current(&host), accepted);
    typed(&mut tui, "<Esc>");
    assert_eq!(current(&host), accepted);
    typed(&mut tui, ":use client.theme<CR>");
    typed(
        &mut tui,
        concat!(
            ":theme.set (theme.at /self/dev/theme) \"bad\" ",
            "[theme.Entry { name: \"unknown\", style: 0 }] []<CR>",
        ),
    );
    assert_eq!(current(&host), accepted);
    let failed = frame(&mut tui);
    assert!(failed.status.contains("Invalid"), "{}", failed.status);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/vim/messages").unwrap();
    let bytes = ops::bytes(&ctx, rd).unwrap();
    let notices = reovim_client_region::messages::parse(&bytes).unwrap();
    assert!(notices.iter().any(|notice| {
        notice.level <= 3 && notice.text.contains("Invalid")
    }));
    assert_eq!(source(&host), b"unchanged\nnext\n");
}
