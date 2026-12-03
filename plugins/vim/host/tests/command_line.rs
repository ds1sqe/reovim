//! The colon surface preserves Ex words across the declared line service.

mod common;
use common::completed as typed;

use std::rc::Rc;

use common::one;
use reovim_client::Host;
use reovim_client_api::exec;
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, said};
use reovim_sdk::{cell, decode, env, ops, walk::ROOT};

fn over(name: &str) -> (Rig, Rc<Host>, Rc<Editor>, Tui) {
    let rig = Rig::new(name);
    rig.file("file", b"a b\ntwo\na b\n");
    rig.file("other", b"other\n");
    let host = rig.scripted();
    let search = reovim_module_search::boot("");
    host.load("search", search.module, search.drivers).unwrap();
    let editor = Editor::new();
    let tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some("file"),
        None,
    )
    .unwrap();
    (rig, host, editor, tui)
}

fn line(host: &Host, text: &str) -> exec::LineResult {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let service = cell::resolve(ctx, ROOT, "/self/fipe/exec").unwrap();
    let h = ctx.open(service, Rights::WRITE).unwrap();
    let result = exec::Call(&mut ctx, h)
        .line(exec::Line {
            label: String::new(),
            surface: "/self/vim".into(),
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
    decode(&ops::bytes(ctx, result).unwrap()).unwrap()
}

fn success(host: &Host, text: &str) -> String {
    let result = line(host, text);
    assert_eq!(result.tier, 0, "{text}: {result:?}");
    assert!(result.diagnostics.is_empty(), "{text}: {result:?}");
    assert!(result.fault.is_empty(), "{text}: {result:?}");
    String::from_utf8(result.output).unwrap()
}

fn command(editor: &Editor, host: &Host, tui: &mut Tui, text: &str) -> Step {
    editor.line(&host.own(), text).unwrap();
    let step = tui.tick().unwrap();
    common::completed_step(host, tui, step)
}

fn set(host: &Host, key: &str, value: &str) {
    let ctx = host.own();
    let home = cell::resolve(&ctx, ROOT, "/self/vim").unwrap();
    env::set(&ctx, home, env::Level::Surface, key, value).unwrap();
}

#[test]
fn line_service_runs_every_argument_shape_at_the_vim_surface() {
    let (rig, host, editor, mut tui) = over("vim-line-shapes");
    assert_eq!(success(&host, "nohlsearch"), "");
    assert_eq!(success(&host, "write \"my file\""), "writing\n");
    tui.tick().unwrap();
    common::settled(&host, &mut tui);
    assert_eq!(rig.disk("my file"), b"a b\ntwo\na b\n");
    success(&host, "set \"ic hls\"");
    assert_eq!(common::cat(&host, "options/ignorecase"), "1\n");
    success(&host, "substitute \"/a b/c d/\"");
    assert_eq!(editor.text(), "c d\ntwo\na b\n");
    set(&host, "range", "2");
    success(&host, "delete");
    assert_eq!(editor.text(), "c d\na b\n");
    set(&host, "range", "%");
    assert_eq!(success(&host, "global \"/a/s/b/z/\""), "");
    assert_eq!(editor.text(), "c d\na z\n");
    command(&editor, &host, &mut tui, "set ic");
    assert_eq!(editor.text(), "c d\na z\n");
    command(&editor, &host, &mut tui, "g/a/s/z/z/");
    assert_eq!(editor.text(), "c d\na z\n");
    set(&host, "range", "");
    success(&host, "goto \"1\"");
    assert_eq!(editor.position(), (0, 0));
    assert!(success(&host, "point -relative").contains("file:1"));
    success(&host, "bind \"<C-r>\" \"search --backward\"");
    assert!(common::cat(&host, "keymap").contains("search --backward"));
    success(&host, "search \"a z\"");
    assert_eq!(editor.position(), (1, 0));
    set(&host, "bang", "true");
    success(&host, "edit \"other\"");
    tui.tick().unwrap();
    assert_eq!(editor.text(), "other\n");
    command(&editor, &host, &mut tui, "buffers");
    let listing = editor.text();
    assert!(listing.contains("file"), "{listing}");
    assert!(listing.contains("other"), "{listing}");
    assert!(listing.lines().any(|row| row.ends_with("other")));
    typed(&host, &mut tui, "q");
    success(&host, "buffer \"0\"");
    tui.tick().unwrap();
    assert_eq!(editor.text(), "c d\na z\n");
    set(&host, "bang", "true");
    success(&host, "quit");
    assert_eq!(tui.tick().unwrap(), Step::Quit(0));
}

#[test]
fn colon_quotes_the_tail_once_and_expands_abbreviations() {
    let (rig, host, editor, mut tui) = over("vim-colon-tail");
    command(&editor, &host, &mut tui, "w my file");
    assert_eq!(rig.disk("my file"), b"a b\ntwo\na b\n");
    command(&editor, &host, &mut tui, "s/a b/c d/");
    assert_eq!(editor.text(), "c d\ntwo\na b\n");
    command(&editor, &host, &mut tui, "bind <C-r> search --backward");
    assert!(common::cat(&host, "keymap").contains("search --backward"));
    command(&editor, &host, &mut tui, "bind <C-t> search \"a b\" | put path");
    assert!(common::cat(&host, "keymap").contains("search \"a b\" | put path"));
    command(&editor, &host, &mut tui, "se ic");
    assert_eq!(common::cat(&host, "options/ignorecase"), "1\n");
    command(&editor, &host, &mut tui, "2d");
    assert_eq!(editor.text(), "c d\na b\n");
    let home = cell::resolve(&host.own(), ROOT, "/self/vim").unwrap();
    assert_eq!(env::get(&host.own(), home, "range").unwrap(), Some("2".into()));
    assert_eq!(command(&editor, &host, &mut tui, "q!"), Step::Quit(0));
}

#[test]
fn raw_unknown_diagnostics_get_vim_words_only_at_the_colon_host() {
    let (_rig, host, editor, mut tui) = over("vim-colon-unknown");
    let result = line(&host, "nonesuch");
    assert_eq!(result.tier, 2);
    assert!(result.diagnostics.contains("unknown name"), "{result:?}");
    command(&editor, &host, &mut tui, "nonesuch");
    assert_eq!(said(&mut tui), "E492: Not an editor command: nonesuch");
    command(&editor, &host, &mut tui, "2edit other");
    assert_eq!(said(&mut tui), "E481: No range allowed");
    let result = line(&host, "edit \"other\"");
    assert_eq!(result.tier, 1, "{result:?}");
    assert!(
        String::from_utf8(result.output)
            .unwrap()
            .contains("E481: No range allowed")
    );
}

#[test]
fn globals_track_edits_and_keep_one_undo_group() {
    let (_rig, host, editor, mut tui) = over("vim-colon-global");
    command(&editor, &host, &mut tui, "g/a/d");
    assert_eq!(editor.text(), "two\n");
    typed(&host, &mut tui, "u");
    assert_eq!(editor.text(), "a b\ntwo\na b\n");
    command(&editor, &host, &mut tui, "g/a/g/a/d");
    assert_eq!(said(&mut tui), "E147: Cannot do :global recursive");
    assert_eq!(editor.text(), "a b\ntwo\na b\n");
    command(&editor, &host, &mut tui, "v/a/d");
    assert_eq!(editor.text(), "a b\na b\n");
}

#[test]
fn colon_keeps_existing_shell_commands_until_the_parser_cutover() {
    let (_rig, host, _editor, mut tui) = over("vim-colon-shell");
    let coreutils = reovim_module_coreutils::boot("");
    host.load("coreutils", coreutils.module, coreutils.drivers).unwrap();
    typed(&host, &mut tui, "ma:cat /self/vim/marks<CR>");
    assert_eq!(said(&mut tui), "a 1 0");
}

#[test]
fn a_global_uses_vims_command_arguments() {
    let (rig, host, editor, mut tui) = over("vim-global-args");
    command(&editor, &host, &mut tui, "g/a/point -relative");
    assert_eq!(said(&mut tui), "file:3");
    command(&editor, &host, &mut tui, "g/a/bind <Space>w write");
    assert!(common::cat(&host, "keymap").contains("bind <Space>w write"));
    command(&editor, &host, &mut tui, "g/a/write my file");
    assert_eq!(rig.disk("my file"), b"a b\ntwo\na b\n");
    command(&editor, &host, &mut tui, "g/a/pwd");
    assert_eq!(said(&mut tui), "E492: Not an editor command: pwd");
}
