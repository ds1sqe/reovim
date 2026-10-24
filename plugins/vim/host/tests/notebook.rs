//! Notebook output stays outside source, cursor motion and publication.

use std::rc::Rc;

use reovim_client::Host;
use reovim_client::dev::{Clip, Table};
use reovim_client_api::{looks, notebook};
use reovim_client_tui::{Step, Tui};
use reovim_kernel_interface::{Calls, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, sgr, walk::ROOT};

const SOURCE: &str = concat!(
    "1 + 1\n# %%\n",
    "failure: Result<I64, String> = Err \"failed\"\nfailure\n",
    "# %%\nmissing\n",
);

fn editor(rig: &Rig) -> (Rc<Host>, Tui) {
    let host = rig.utilities();
    let booted = reovim_plugin_notebook::boot();
    host.load("notebook", booted.module, booted.drivers).unwrap();
    let vim = Editor::new();
    let table: Table =
        Box::new(move |_| Some((String::from("vim"), vim.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some("note.fipe"), None)
        .unwrap();
    (host, tui)
}

fn run(tui: &mut Tui, cell: u64) {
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
            .runs(looks::Range { from: 0, to: SOURCE.len() as u64 })
            .unwrap(),
        []
    );
    notebook::Call(&mut ctx, h).restart().unwrap();
    assert_eq!(tui.tick(), Ok(Step::Changed));
    assert_eq!(frame(&mut tui).lines, SOURCE.lines().collect::<Vec<_>>());
    ops::shut(ctx, &[h, lh]);
}

#[test]
#[ignore = "release timing probe; run explicitly with --nocapture"]
fn three_visible_outputs_frame_budget() {
    let rig = Rig::new("notebook-frame-budget");
    rig.file("note.fipe", b"1 + 1\n# %%\n2 + 2\n# %%\n3 + 3\n");
    let (_, mut tui) = editor(&rig);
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
    let mut samples = Vec::new();
    for i in 0..200 {
        for key in ["j", "k"] {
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
        samples[199], samples[379], samples[395], samples[399]
    );
    assert!(samples[399] < 16_000_000, "16 ms hard limit");
}
