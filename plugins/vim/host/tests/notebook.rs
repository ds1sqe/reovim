//! Notebook output stays outside source, cursor motion and publication.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_api::{looks, notebook};
use reovim_client_tui::Step;
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened};

#[path = "common/stepped.rs"]
mod stepped;
use reovim_sdk::{cell, ops, sgr, walk::ROOT};
use stepped::{Owner, Stepped, typed};

const SOURCE: &str = concat!(
    "1 + 1\n# %%\n",
    "failure: Result<I64, String> = Err \"failed\"\nfailure\n",
    "# %%\nmissing\n",
);

fn editor(rig: &Rig) -> (Rc<Host>, Stepped) {
    let host = rig.utilities();
    let vim = Editor::new();
    let owner = Owner::new(host.clone(), vim.clone());
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some("note.fipe"), None)
        .unwrap();
    (host, owner.with(tui))
}

fn run(tui: &mut Stepped, cell: u64) {
    typed(tui, ":use client.notebook<CR>");
    typed(
        tui,
        &format!(
            concat!(
                ":notebook.run (notebook.at ",
                "/self/notebook/0) {cell}<CR>"
            ),
            cell = cell
        ),
    );
}

#[test]
fn cell_output_stales_saves_and_retires_through_the_editor() {
    let rig = Rig::new("notebook-editor");
    rig.file("note.fipe", SOURCE.as_bytes());
    let (host, mut tui) = editor(&rig);
    frame(&mut tui);
    run(&mut tui, 0);
    run(&mut tui, 1);
    let shown = frame(&mut tui);
    assert_eq!(
        &shown.lines[..7],
        [
            "1 + 1",
            "2",
            "# %%",
            "failure: Result<I64, String> = Err \"failed\"",
            "failure",
            "failed",
            "# %%",
        ]
    );
    assert_eq!(shown.runs[1][0].style, sgr::look(sgr::GREEN));
    assert_eq!(shown.runs[5][0].style, sgr::look(sgr::RED));
    typed(&mut tui, "j");
    assert_eq!(frame(&mut tui).cursor.0, 2);
    typed(&mut tui, "gg0r9");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[1], "2");
    assert_eq!(shown.runs[1][0].style, sgr::look(sgr::DIM));
    typed(&mut tui, ":w<CR>");
    reovim_rig::finish_write(&host, &mut tui);
    assert_eq!(rig.disk("note.fipe"), SOURCE.replacen('1', "9", 1).as_bytes());
    run(&mut tui, 2);
    let shown = frame(&mut tui);
    assert!(
        shown.lines.iter().any(|line| line.contains("unknown name")),
        "{shown:?}"
    );
    let source = shown.lines.iter().position(|line| line == "missing").unwrap();
    assert_eq!(shown.runs[source][0].style, sgr::look(sgr::RED));
    typed(&mut tui, ":bd<CR>");
    assert!(!frame(&mut tui).lines.iter().any(|line| line == "failed"));
    let ctx = host.own();
    assert!(cell::resolve(&ctx, ROOT, "/self/notebook/0").is_err());
}

#[test]
fn idle_runs_notify_and_content_restoration_clears_stale_style() {
    let rig = Rig::new("notebook-idle");
    rig.file("note.fipe", SOURCE.as_bytes());
    let (host, mut tui) = editor(&rig);
    frame(&mut tui);
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let node = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
    let h = ctx.open(node, Rights::READ.union(Rights::WRITE)).unwrap();
    let reply = notebook::Call(&mut ctx, h).run(0).unwrap();
    ops::bytes(ctx, reply).unwrap();
    assert_eq!(tui.tick(), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).lines[1], "2");
    typed(&mut tui, "GrMu");
    assert_eq!(frame(&mut tui).runs[1][0].style, sgr::look(sgr::GREEN));
    typed(&mut tui, "ggr9u");
    assert_eq!(frame(&mut tui).runs[1][0].style, sgr::look(sgr::GREEN));
    let looks = cell::resolve(ctx, node, "looks").unwrap();
    let lh = ctx.open(looks, Rights::READ).unwrap();
    assert_eq!(
        looks::Call(&mut ctx, lh)
            .runs(looks::Range {
                window: reovim_client_api::NONE,
                from: 0,
                to: SOURCE.len() as u64
            })
            .unwrap()
            .items,
        []
    );
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(tui.tick(), Ok(Step::Changed));
    let expected: Vec<_> = SOURCE.lines().collect();
    assert_eq!(frame(&mut tui).lines[..expected.len()], expected);
    ops::shut(ctx, &[h, lh]);
}

#[test]
#[ignore = "release timing probe; run explicitly with --nocapture"]
fn three_visible_outputs_frame_budget() {
    let rig = Rig::new("notebook-frame-budget");
    rig.file("note.fipe", b"1 + 1\n# %%\n2 + 2\n# %%\n3 + 3\n");
    let (host, mut tui) = editor(&rig);
    for cell in 0..3 {
        run(&mut tui, cell);
    }
    let shown = frame(&mut tui);
    for output in ["2", "4", "6"] {
        assert!(shown.lines.iter().any(|line| line == output), "{shown:?}");
    }
    for _ in 0..10 {
        typed(&mut tui, "jk");
        frame(&mut tui);
    }
    for _ in 0..1000 {
        let start = std::time::Instant::now();
        println!("clock,{}", start.elapsed().as_nanos());
    }
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let node = cell::resolve(ctx, ROOT, "/self/notebook/0").unwrap();
    let h = ctx.open(node, Rights::WRITE).unwrap();
    for i in 0..100 {
        let start = std::time::Instant::now();
        let reply = notebook::Call(&mut ctx, h).run(0).unwrap();
        let bytes = ops::bytes(ctx, reply).unwrap();
        let elapsed = start.elapsed().as_nanos();
        let run: notebook::Run = reovim_sdk::decode(&bytes).unwrap();
        assert_eq!(run.result.output, b"2\n");
        println!("cell,{i},{elapsed}");
    }
    ops::close(ctx, h).unwrap();
    let mut samples = Vec::new();
    for i in 0..200 {
        for key in ["j", "k", "<C-CR>"] {
            let start = std::time::Instant::now();
            typed(&mut tui, key);
            let shown = frame(&mut tui);
            let elapsed = start.elapsed().as_nanos();
            assert_eq!(shown.lines[1], "2");
            println!("sample,{i},{key},{elapsed}");
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    println!(
        "Client key-to-display ns p50={} p95={} p99={} max={}",
        samples[299], samples[569], samples[593], samples[599]
    );
    assert!(samples[599] < 16_000_000, "16 ms hard limit");
}

#[test]
fn default_keys_run_advance_keep_position_and_refresh_stale_output() {
    let rig = Rig::new("notebook-default-keys");
    rig.file("note.fipe", b"1 + 1\n# %%\n  2 + 2\n# %%\n3 + 3\n");
    let (_, mut tui) = editor(&rig);
    typed(&mut tui, "<S-CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[1], "2");
    assert_eq!(shown.cursor, (3, 0));
    typed(&mut tui, "<S-CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[4], "4");
    assert_eq!(shown.cursor, (6, 0));
    typed(&mut tui, "l<S-CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[7], "6");
    assert_eq!(shown.cursor, (6, 1), "last cell keeps its column");
    typed(&mut tui, "gg0r9");
    let shown = frame(&mut tui);
    assert_eq!(shown.runs[1][0].style, sgr::look(sgr::DIM));
    typed(&mut tui, "<C-CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[1], "10");
    assert_eq!(shown.runs[1][0].style, sgr::look(sgr::GREEN));
    assert_eq!(shown.cursor, (0, 0));
    typed(&mut tui, "i <C-CR>");
    let shown = frame(&mut tui);
    assert_eq!(shown.lines[0], " 9 + 1");
    assert_eq!(shown.lines[1], "10");
    assert_eq!(shown.cursor, (0, 1));
    typed(&mut tui, "<S-CR>");
    assert_eq!(frame(&mut tui).cursor, (3, 0));
    typed(&mut tui, " <Esc>");
    assert!(frame(&mut tui).lines[3].starts_with("   2"));
}

#[test]
fn run_all_stops_at_failure_and_restart_retires_names() {
    let rig = Rig::new("notebook-commands");
    rig.file("note.fipe", b"x = 2\n# %%\nx * 3\n# %%\nmissing\n");
    let (host, mut tui) = editor(&rig);
    typed(&mut tui, ":FipeRunAll<CR>");
    let shown = frame(&mut tui);
    assert!(shown.lines.iter().any(|line| line == "6"), "{shown:?}");
    assert!(shown.lines.iter().any(|line| line.contains("unknown name")));
    typed(&mut tui, ":FipeRestart<CR>");
    assert_eq!(frame(&mut tui).lines[2], "x * 3");
    typed(&mut tui, "2j<C-CR>");
    assert!(frame(&mut tui).lines.iter().any(|l| l.contains("unknown name")));
    let result =
        reovim_rig::bins::line(&host.own(), "/self/vim", "help \"FipeRunAll\"")
            .unwrap();
    assert!(
        String::from_utf8(result.output).unwrap().contains("Run every cell")
    );
}

#[test]
fn a_failed_cell_keeps_the_lines_of_its_output() {
    let rig = Rig::new("notebook-failed-lines");
    let source = "failure: Result<I64, String> = Err \"one\\ntwo\"\nfailure\n";
    rig.file("note.fipe", source.as_bytes());
    let host = rig.utilities();
    let vim = Editor::new();
    let owner = Owner::new(host.clone(), vim.clone());
    let shown = vim.clone();
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), shown.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some("note.fipe"), None)
        .unwrap();
    let mut tui = owner.with(tui);
    typed(&mut tui, ":FipeRun<CR>");
    frame(&mut tui);
    assert_eq!(vim.message(), "one\ntwo");
}

#[test]
fn user_init_can_override_the_default_modified_enter_binding() {
    let rig = Rig::new("notebook-key-override");
    rig.file("note.fipe", b"1 + 1\n");
    let host = rig.utilities();
    let vim = Editor::with_init("bind <C-CR> set ic\n".into());
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note.fipe"), None)
            .unwrap();
    reovim_rig::typed(&mut tui, "<C-CR>");
    let ctx = host.own();
    let option =
        cell::resolve(&ctx, ROOT, "/self/vim/options/ignorecase").unwrap();
    assert_eq!(ops::bytes(&ctx, option).unwrap(), b"1\n");
}

#[test]
fn a_nested_runtime_fault_does_not_retire_the_buffer_session() {
    let rig = Rig::new("notebook-nested-fault");
    rig.file(
        "note.fipe",
        b"kept = 40\n# %%\ncat /module/fs/root/missing\n# %%\nkept + 2\n",
    );
    let (_, mut tui) = editor(&rig);
    frame(&mut tui);
    typed(&mut tui, ":FipeRun<CR>:3<CR>:FipeRun<CR>");
    let failed = frame(&mut tui);
    assert!(failed.status.contains("host:"), "{failed:?}");
    assert!(!failed.status.contains("Stale"), "{failed:?}");
    typed(&mut tui, ":5<CR>:FipeRun<CR>");
    let kept = frame(&mut tui);
    assert!(kept.lines.iter().any(|line| line == "42"), "{kept:?}");
}

#[test]
fn typed_interrupt_keeps_the_session_and_a_moved_cursor() {
    let rig = Rig::new("notebook-interrupt-key");
    rig.file(
        "note.fipe",
        concat!(
            "loop: I64 -> I64 = n => loop (n + 1)\nloop 0\n",
            "# %%\n6 * 7\n",
        )
        .as_bytes(),
    );
    let (host, mut tui) = editor(&rig);
    typed(&mut tui, ":FipeRunNext<CR>");
    assert!(frame(&mut tui).lines.iter().any(|line| line == "[running]"));
    typed(&mut tui, "j<C-c>");
    let shown = frame(&mut tui);
    assert!(shown.lines.iter().any(|line| line == "interrupted"));
    assert_eq!(shown.cursor.0, 1);
    typed(&mut tui, ":4<CR>:FipeRun<CR>");
    assert!(frame(&mut tui).lines.iter().any(|line| line == "42"));
    assert_eq!(
        ops::bytes(
            &host.own(),
            cell::resolve(&host.own(), ROOT, "/self/dev/buffers/0",).unwrap()
        )
        .unwrap(),
        rig.disk("note.fipe")
    );
}
