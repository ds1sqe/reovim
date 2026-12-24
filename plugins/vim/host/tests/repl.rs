//! REPL entries share only their chosen surface and remain transcript text.

mod common;
#[path = "common/stepped.rs"]
mod stepped;
use stepped::{Owner, Stepped, typed};

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::Clip;
use reovim_client_api::{Key, looks, notebook};
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, lines, opened, said, status};
use reovim_sdk::{cell, decode, ops, sgr, walk::ROOT};

fn scene(
    name: &str,
    file: &str,
    source: &[u8],
) -> (Rig, Rc<Host>, Rc<Editor>, Stepped) {
    let rig = Rig::new(name);
    rig.file(file, source);
    let host = rig.utilities();
    let editor = Editor::new();
    let owner = Owner::new(host.clone(), editor.clone());
    let tui = opened(
        &host,
        common::one(editor.clone()),
        Clip::none(),
        "",
        Some(file),
        None,
    )
    .unwrap();
    (rig, host, editor, owner.with(tui))
}

fn enter(tui: &mut Stepped, text: &str) {
    typed(tui, text);
    tui.key(Key::Enter).unwrap();
}

#[test]
fn recorded_submit_replays_through_the_same_entry_path() {
    let (_rig, _host, editor, mut tui) =
        scene("repl-macro", "plain", b"ordinary\n");
    typed(&mut tui, ":FipeRepl<CR><Esc>qaA1 + 1<CR><Esc>q@a");
    assert_eq!(editor.text(), "fipe> 1 + 1\n2\nfipe> 1 + 1\n2\nfipe> ");
}

#[test]
fn shared_names_failures_history_and_restart_use_the_notebook_session() {
    let (rig, host, editor, mut tui) =
        scene("repl-shared", "note.fipe", b"x = 2\n# %%\nx * 3\n");
    typed(&mut tui, ":FipeRun<CR>:FipeRepl<CR>");
    assert!(status(&mut tui).starts_with("[Fipe REPL 1]"));
    assert_eq!(lines(&mut tui)[..1], ["fipe> "]);
    enter(&mut tui, "x * 3");
    assert_eq!(lines(&mut tui)[..3], ["fipe> x * 3", "6", "fipe> "]);
    enter(&mut tui, "missing");
    assert!(lines(&mut tui).iter().any(|line| line.contains("unknown name")));
    let shown = frame(&mut tui);
    assert!(shown.runs[1].iter().any(|run| run.style == sgr::look(sgr::GREEN)));
    enter(&mut tui, "x");
    assert!(editor.text().contains("fipe> x\n2\n"));
    tui.key(Key::Up).unwrap();
    assert!(editor.text().ends_with("fipe> x"));
    tui.key(Key::Down).unwrap();
    assert!(editor.text().ends_with("fipe> "));
    typed(&mut tui, "<Esc>:FipeRestart<CR>");
    assert!(editor.text().contains("[session restarted]"));
    let ctx = host.own();
    let node = cell::resolve(&ctx, ROOT, "/self/notebook/0").unwrap();
    let h = ctx.open(node, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    let reply = notebook::Call(&mut caller, h).cells().unwrap();
    let cells: notebook::Cells =
        decode(&ops::bytes(&ctx, reply).unwrap()).unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(cells.runs, []);
    typed(&mut tui, "A");
    enter(&mut tui, "x");
    assert!(
        lines(&mut tui).iter().any(|line| line.contains("unknown name: x"))
    );
    assert_eq!(rig.disk("note.fipe"), b"x = 2\n# %%\nx * 3\n");
}

#[test]
fn standalone_repl_keeps_names_refuses_writes_and_disposes_on_leave() {
    let (rig, host, editor, mut tui) = scene("repl-own", "plain", b"source\n");
    typed(&mut tui, ":FipeRepl<CR>");
    let ctx = host.own();
    let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap();
    enter(&mut tui, "x = 7");
    enter(&mut tui, "x + 1");
    assert!(editor.text().contains("fipe> x + 1\n8\n"));
    for command in [":w<CR>", ":w copy<CR>", ":1w! copy<CR>", ":wall<CR>"] {
        typed(&mut tui, "<Esc>");
        typed(&mut tui, command);
        assert!(said(&mut tui).contains("transcript writes are refused"));
    }
    assert!(!rig.dir().join("copy").exists());
    typed(&mut tui, ":e plain<CR>");
    assert_eq!(lines(&mut tui)[..1], ["source"]);
    assert!(ops::info(&ctx, draft).is_err());
    assert_eq!(rig.disk("plain"), b"source\n");
}

#[test]
fn closed_notebook_refuses_without_rebinding_and_keeps_transcript() {
    let (_rig, host, editor, mut tui) =
        scene("repl-source-close", "a.fipe", b"x = 2\n");
    typed(&mut tui, ":FipeRun<CR>:FipeRepl<CR>");
    enter(&mut tui, "x");
    typed(&mut tui, "<Esc>:bd 0<CR>A");
    enter(&mut tui, "x");
    assert!(editor.text().contains("fipe> x\n2\n"));
    assert!(editor.text().contains("bound session is closed"));
    let ctx = host.own();
    assert!(cell::resolve(&ctx, ROOT, "/self/dev/buffers/0").is_err());
}

#[test]
fn diagnostic_looks_follow_edits_without_virtual_output() {
    let (_rig, host, editor, mut tui) = scene("repl-looks", "a.fipe", b"1\n");
    typed(&mut tui, ":FipeRepl<CR>");
    enter(&mut tui, "missing");
    let ctx = host.own();
    let node = cell::resolve(&ctx, ROOT, "/self/vim/1/looks").unwrap();
    let read = |from, to| {
        let h = ctx.open(node, Rights::READ).unwrap();
        let mut caller: &dyn Calls = &ctx;
        let result = looks::Call(&mut caller, h)
            .runs(looks::Range { window: reovim_client_api::NONE, from, to })
            .unwrap();
        ops::close(&ctx, h).unwrap();
        result.items
    };
    let source = read(0, 13);
    assert!(source.iter().any(|span| span.from == 6
        && span.to == 13
        && span.style == sgr::RED
        && span.priority == 100));
    typed(&mut tui, "<Esc>gg0iλ<Esc>");
    let source = read(0, 15);
    assert!(
        source.iter().any(|span| span.from == 8
            && span.to == 15
            && span.priority == 100)
    );
    typed(&mut tui, "gg0fmrx");
    assert!(editor.text().starts_with("λfipe> xissing"));
    assert!(!read(0, 15).iter().any(|span| span.priority == 100));
    let h = ctx.open(node, Rights::READ).unwrap();
    let mut caller: &dyn Calls = &ctx;
    assert_eq!(
        looks::Call(&mut caller, h)
            .lines(looks::Range {
                window: reovim_client_api::NONE,
                from: 0,
                to: editor.text().len() as u64
            })
            .unwrap(),
        []
    );
    ops::close(&ctx, h).unwrap();
}

#[test]
fn quit_disposes_the_transcript_and_preserves_exit_codes() {
    for (command, code) in [(":q<CR>", 0), (":q!<CR>", 0), (":cq<CR>", 1)] {
        let (_rig, host, editor, mut tui) =
            scene("repl-quit", "a.fipe", b"1\n");
        // Nobody is asked for the transcript, the server's editor included.
        editor.runs_server(true);
        typed(&mut tui, ":FipeRepl<CR>");
        enter(&mut tui, "kept = 2");
        typed(&mut tui, "<Esc>");
        let ctx = host.own();
        let draft = cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap();
        let step = typed(&mut tui, command);
        assert_eq!(step, reovim_client_tui::Step::Quit(code));
        assert_eq!(tui.tick().unwrap(), reovim_client_tui::Step::Quit(code));
        assert!(ops::info(&ctx, draft).is_err());
        assert!(cell::resolve(&ctx, ROOT, "/self/vim/1/looks").is_err());
    }
    for (command, code) in [(":q<CR>", 0), (":q!<CR>", 0), (":cq<CR>", 1)] {
        let (_rig, _host, _editor, mut tui) =
            scene("ordinary-quit", "plain", b"a\n");
        assert_eq!(
            typed(&mut tui, command),
            reovim_client_tui::Step::Quit(code)
        );
    }
}

#[test]
fn prefix_history_restores_the_input_and_multiline_editing_uses_vim() {
    let (_rig, _host, editor, mut tui) = scene("repl-history", "plain", b"a\n");
    typed(&mut tui, ":FipeRepl<CR>");
    enter(&mut tui, "other = 7");
    enter(&mut tui, "x = 2");
    enter(&mut tui, "x + 1");
    typed(&mut tui, "x");
    tui.key(Key::Up).unwrap();
    assert!(editor.text().ends_with("fipe> x + 1"));
    tui.key(Key::Up).unwrap();
    assert!(editor.text().ends_with("fipe> x = 2"));
    tui.key(Key::Down).unwrap();
    assert!(editor.text().ends_with("fipe> x + 1"));
    tui.key(Key::Down).unwrap();
    assert!(editor.text().ends_with("fipe> x"));
    typed(&mut tui, "<BS>");
    typed(&mut tui, "value = {<Esc>o1<Esc>o}");
    assert!(editor.text().ends_with("fipe> value = {\n1\n}\n"));
    tui.key(Key::Enter).unwrap();
    assert!(!editor.text().contains("....>"));
    enter(&mut tui, "value");
    assert!(editor.text().contains("fipe> value\n1\n"));
    tui.key(Key::Up).unwrap();
    tui.key(Key::Up).unwrap();
    assert!(editor.text().ends_with("fipe> value = {\n1\n}"));
    tui.key(Key::Down).unwrap();
    tui.key(Key::Down).unwrap();
    assert!(editor.text().ends_with("fipe> "));
}

#[test]
fn editing_old_source_does_not_execute_it_or_capture_the_new_entry() {
    let (_rig, _host, editor, mut tui) =
        scene("repl-old-edit", "plain", b"a\n");
    typed(&mut tui, ":FipeRepl<CR>");
    enter(&mut tui, "x = 2");
    typed(&mut tui, "<Esc>gg0f2r9A<CR><Esc>GA");
    assert!(editor.text().starts_with("fipe> x = 9\n\nfipe> "));
    enter(&mut tui, "x");
    assert!(editor.text().contains("fipe> x\n2\n"));
    enter(&mut tui, "\"fipe> fake\"");
    tui.key(Key::Up).unwrap();
    assert!(editor.text().ends_with("fipe> \"fipe> fake\""));
}

#[test]
fn scratch_notebooks_share_their_recorded_session_and_reinvoking_keeps_it() {
    let (_rig, host, editor, mut tui) =
        scene("repl-run-classification", "plain", b"x = 9\n");
    typed(&mut tui, ":FipeRun<CR>:FipeRepl<CR>");
    enter(&mut tui, "x");
    assert!(editor.text().contains("fipe> x\n9\n"));
    let ctx = host.own();
    let before = cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap();
    typed(&mut tui, "<Esc>:FipeRepl<CR>A");
    enter(&mut tui, "x + 1");
    assert!(editor.text().contains("fipe> x + 1\n10\n"));
    assert_eq!(
        cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap(),
        before
    );
}

#[test]
fn an_ordinary_modified_scratch_keeps_its_guard() {
    let (_rig, host, editor, mut tui) = scene("repl-scratch-guard", "new", b"");
    typed(&mut tui, ":e absent<CR>iunsaved<Esc>:FipeRepl<CR>");
    assert!(said(&mut tui).contains("No write since last change"));
    assert_eq!(editor.text(), "unsaved");
    let ctx = host.own();
    assert!(cell::resolve(&ctx, ROOT, "/self/dev/buffers/2").is_err());
}

#[test]
fn refusing_the_repl_view_leaves_the_old_buffer_usable() {
    let rig = Rig::new("repl-no-view");
    rig.file("plain", b"abc\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let held = editor;
    let table: reovim_client::dev::Table = Box::new(move |want| match want {
        reovim_client::dev::Want::Cell => Some(("vim".into(), held.booted())),
        _ => None,
    });
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("plain"), None).unwrap();
    reovim_rig::typed(&mut tui, ":FipeRepl<CR>");
    assert!(said(&mut tui).contains("region switch was refused"));
    assert_eq!(lines(&mut tui)[..1], ["abc"]);
    reovim_rig::typed(&mut tui, "x");
    assert_eq!(lines(&mut tui)[..1], ["bc"]);
    assert!(cell::resolve(&host.own(), ROOT, "/self/dev/buffers/1").is_err());
}

#[test]
fn a_scratch_notebook_returns_with_its_text_and_save_guard() {
    let (_rig, host, editor, mut tui) =
        scene("repl-scratch-notebook", "base", b"a\n");
    typed(&mut tui, ":e missing<CR>ix = 9<Esc>:FipeRun<CR>");
    let ctx = host.own();
    let source = cell::resolve(&ctx, ROOT, "/self/dev/buffers/1").unwrap();
    typed(&mut tui, ":FipeRepl<CR>");
    let transcript = cell::resolve(&ctx, ROOT, "/self/dev/buffers/2").unwrap();
    enter(&mut tui, "x");
    assert!(editor.text().contains("fipe> x\n9\n"));
    typed(&mut tui, "<Esc>:bd 1<CR>");
    assert_eq!(
        said(&mut tui),
        "E89: No write since last change for buffer \"missing\" \
         (add ! to override)"
    );
    typed(&mut tui, ":bd<CR>");
    assert_eq!(tui.over(), Some(source));
    assert_eq!(editor.text(), "x = 9");
    assert!(ops::info(&ctx, transcript).is_err());
    let step = typed(&mut tui, ":q<CR>");
    assert_ne!(step, reovim_client_tui::Step::Quit(0));
    assert!(said(&mut tui).contains("No write since last change"));
}

#[test]
fn quitting_a_repl_preserves_an_unsaved_scratch_notebook() {
    let (_rig, host, editor, mut tui) =
        scene("repl-origin-quit", "base", b"a\n");
    typed(&mut tui, ":e missing<CR>ix = 9<Esc>:FipeRun<CR>:FipeRepl<CR>");
    enter(&mut tui, "x");
    let step = typed(&mut tui, "<Esc>:q<CR>");
    assert_ne!(step, reovim_client_tui::Step::Quit(0));
    assert_eq!(editor.text(), "x = 9");
    assert_eq!(
        said(&mut tui),
        "E162: No write since last change for buffer \"missing\""
    );
    assert!(cell::resolve(&host.own(), ROOT, "/self/dev/buffers/2").is_err());
}

#[test]
#[ignore = "release timing probe; run explicitly with --nocapture"]
fn repl_input_frame_budget() {
    let (_rig, host, _editor, mut tui) =
        scene("repl-frame-budget", "note.fipe", b"x = 2\n");
    typed(&mut tui, ":FipeRun<CR>:FipeRepl<CR>");
    enter(&mut tui, "x * 3");
    let ctx = host.own();
    let node = cell::resolve(&ctx, ROOT, "/self/fipe/exec").unwrap();
    for i in 0..100 {
        let start = std::time::Instant::now();
        let reply: reovim_kernel_interface::Rd = decode(
            &ops::call(
                &ctx,
                node,
                reovim_client_api::exec::hash(),
                &reovim_client_api::exec::decl().methods[2],
                reovim_sdk::encode(&reovim_client_api::exec::Line {
                    surface: "/self/dev/buffers/0".into(),
                    label: "timing".into(),
                    text: "x * 3".into(),
                }),
            )
            .unwrap(),
        )
        .unwrap();
        let result: reovim_client_api::exec::LineResult =
            decode(&ops::bytes(&ctx, reply).unwrap()).unwrap();
        let elapsed = start.elapsed().as_nanos();
        assert_eq!(result.output, b"6\n");
        println!("exec,{i},{elapsed}");
    }
    let mut maximum = 0;
    for i in 0..100 {
        for key in ["x", "<BS>", "<Up>", "<Down>", "1", "<CR>"] {
            let start = std::time::Instant::now();
            typed(&mut tui, key);
            let shown = frame(&mut tui);
            let elapsed = start.elapsed().as_nanos();
            assert!(shown.lines.iter().any(|line| line.starts_with("fipe>")));
            println!("frame,{i},{key},{elapsed}");
            maximum = maximum.max(elapsed);
        }
    }
    assert!(maximum < 16_000_000, "16 ms hard limit: {maximum}");
}
