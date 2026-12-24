use super::{
    Editor, Host, Rig, Tui, editor, frame, install, native, subprocess, typed,
};
use reovim_client_api::Key;
use reovim_kernel_interface::{Calls, Error, Handle, Rights};
use reovim_sdk::ops;
use reovim_syntax_api::view;
use std::rc::Rc;

struct Scene {
    _rig: Rig,
    host: Rc<Host>,
    tui: Tui,
    vim: Rc<Editor>,
    held: Handle,
    from: u64,
    maximum: u128,
    busy: usize,
}

impl Scene {
    fn new(injected: bool) -> Self {
        let rig = Rig::new("fold-frame");
        let corpus = include_str!(
            "../../../../../kernel/abi/tests/syntax/corpus/rust.rs"
        );
        let mut text = if injected { "```rust\n" } else { "" }.to_owned();
        text.push_str("fn target() {}\n");
        while text.len() < 80 * 1024 {
            text.push_str(corpus);
        }
        if injected {
            text.push_str("\n```\n");
        }
        let name = if injected { "fold.md" } else { "fold.rs" };
        rig.file(name, text.as_bytes());
        native(&rig);
        let (host, mut tui, vim) = editor(&rig, name);
        typed(&mut tui, if injected { "j0f{a" } else { "0f{a" });
        let ctx = host.own();
        let draft = tui.over().unwrap();
        let syntax = ops::lookup(&ctx, draft, "syntax").unwrap();
        let held = ctx.open(syntax, Rights::READ).unwrap();
        let from = if injected { 8 } else { 0 };
        println!("fold_fixture,injected={injected},bytes={}", text.len());
        Self { _rig: rig, host, tui, vim, held, from, maximum: 0, busy: 0 }
    }

    fn sample(
        &mut self,
        key: Option<Key>,
        round: usize,
    ) -> Result<view::Folds, Error> {
        let phase = if key.is_some() { "input" } else { "continue" };
        let work = super::tree_work(&self.host);
        let scheduled = super::scheduled();
        let start = std::time::Instant::now();
        match key {
            Some(key) => {
                self.tui.key(key).unwrap();
            }
            None => {
                self.tui.tick().unwrap();
            }
        }
        let queried = std::time::Instant::now();
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        let result = view::Call(&mut ctx, self.held)
            .folds(view::Range { from: self.from, to: self.from + 200 });
        let answered = std::time::Instant::now();
        let _frame = frame(&mut self.tui);
        let elapsed = start.elapsed().as_nanos();
        self.maximum = self.maximum.max(elapsed);
        println!(
            "fold_frame,{phase},{round},{elapsed},status={}",
            result.as_ref().map_or_else(|e| format!("{e:?}"), |_| "ok".into())
        );
        super::tree_schedule(80, phase, round, scheduled);
        println!(
            "fold_stages,{phase},{round},tui_ns={},fold_ns={},frame_ns={}",
            queried.duration_since(start).as_nanos(),
            answered.duration_since(queried).as_nanos(),
            elapsed - answered.duration_since(start).as_nanos()
        );
        let after = super::tree_work(&self.host);
        println!(
            "fold_work,{phase},{round},slices={},slice_ns={},query_ns={}",
            after[0] - work[0],
            after[1] - work[1],
            after[2] - work[2]
        );
        if result == Err(Error::Busy) {
            self.busy += 1;
        }
        result
    }

    fn has_target(&self, answer: &view::Folds, text: &str) {
        assert!(
            answer.items.contains(&view::Fold {
                at: self.from,
                len: text.len() as u64,
            }),
            "whole target fold is missing: {answer:?}"
        );
        assert!(self.vim.text().contains(text));
    }
}

fn ready(scene: &mut Scene, key: Option<Key>, round: usize) -> view::Folds {
    let mut result = scene.sample(key, round);
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        if result != Err(Error::Busy) {
            return result.unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
        result = scene.sample(None, round);
    }
    panic!("folds failed to settle");
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = ops::close(&self.host.own(), self.held);
    }
}

#[test]
fn native_folds_follow_typed_drafts_across_busy_frames() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "folds::native_folds_follow_typed_drafts_across_busy_frames",
            &install(),
        );
        return;
    }
    for injected in [false, true] {
        let mut scene = Scene::new(injected);
        let before = ready(&mut scene, None, 0);
        scene.has_target(&before, "fn target() {}");
        let after = ready(&mut scene, Some(Key::Char('x')), 1);
        assert!(after.generation > before.generation);
        scene.has_target(&after, "fn target() {x}");
        let removed = ready(&mut scene, Some(Key::Backspace), 2);
        assert!(removed.generation > after.generation);
        scene.has_target(&removed, "fn target() {}");
        assert!(scene.busy > 0, "80 KiB cold exact reads must exercise Busy");
    }
}

#[test]
#[ignore = "release-only 80 KiB exact-fold input-to-frame measurements"]
fn native_fold_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("folds::native_fold_frame_budget", &install());
        return;
    }
    let mut maximum = 0;
    for injected in [false, true] {
        let mut scene = Scene::new(injected);
        ready(&mut scene, None, 0);
        for round in 0..100 {
            let answer = ready(&mut scene, Some(Key::Char('x')), round * 2);
            scene.has_target(&answer, "fn target() {x}");
            let answer = ready(&mut scene, Some(Key::Backspace), round * 2 + 1);
            scene.has_target(&answer, "fn target() {}");
        }
        maximum = maximum.max(scene.maximum);
        println!("fold_bound,injected={injected},maximum_ns={}", scene.maximum);
    }
    assert!(maximum < 16_000_000, "exact-fold frame maximum {maximum} ns");
}

const NESTED: &str = concat!(
    "struct Worker;\n",
    "impl Worker {\n",
    "    fn run(&self) {\n",
    "        let f = || {\n",
    "            one();\n",
    "            two();\n",
    "        };\n",
    "        f();\n",
    "    }\n",
    "}\n",
);

fn window_folds(host: &Host, len: u64) -> Vec<reovim_client_api::folds::Fold> {
    use reovim_client_api::{chrome::regions, folds};
    use reovim_sdk::{cell, decode, walk::ROOT};
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows/0/context").unwrap();
    let context: regions::Context =
        decode(&ops::bytes(&ctx, rd).unwrap()).unwrap();
    let h = ctx.open(context.folds, Rights::READ).unwrap();
    let mut call = folds::Call(&mut (&ctx as &dyn Calls), h);
    let revision = call.revision().unwrap();
    let found = call.candidates(folds::Query {
        over: revision.over,
        head: revision.head,
        generation: revision.generation,
        from: 0,
        to: len,
    });
    ops::close(&ctx, h).unwrap();
    found.unwrap()
}

fn settle_window(tui: &mut Tui, vim: &Editor) {
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        tui.tick().unwrap();
        frame(tui);
        if !vim.waiting() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("window syntax folds failed to settle");
}

fn normalized_language(file: &str, source: &str) {
    let rig = Rig::new("language-window-folds");
    rig.file(file, source.as_bytes());
    native(&rig);
    let host = rig.utilities();
    let vim = Editor::new();
    let held = vim.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui = reovim_rig::opened(
        &host,
        table,
        reovim_client::dev::Clip::none(),
        "",
        Some(file),
        None,
    )
    .unwrap();
    typed(&mut tui, ":set fdm=syntax fdc=2<CR>");
    settle_window(&mut tui, &vim);
    let found = window_folds(&host, source.len() as u64);
    assert!(found.iter().any(|v| v.range.lines >= 4));
    assert!(found.iter().all(|v| v.range.lines > 1));
    typed(&mut tui, "zM");
    let closed = frame(&mut tui);
    assert!(closed.lines.iter().any(|s| s.contains("+--")));
    typed(&mut tui, "zR");
    assert!(frame(&mut tui).lines.iter().all(|s| !s.contains("+--")));
    assert_eq!(vim.text(), source);
    println!("normalized_window {file}: {found:?}");
}

#[test]
fn native_syntax_candidates_drive_rust_and_markdown_window_folds() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            concat!(
                "folds::native_syntax_candidates_drive_rust_and_",
                "markdown_window_folds"
            ),
            &install(),
        );
        return;
    }
    normalized_language("nested.rs", NESTED);
    normalized_language(
        "nested.md",
        &format!("# Rust\n\n```rust\n{NESTED}```\n"),
    );
}

#[test]
fn native_window_z_keys_and_typing_remain_responsive_during_busy_syntax() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            concat!(
                "folds::native_window_z_keys_and_typing_remain_",
                "responsive_during_busy_syntax"
            ),
            &install(),
        );
        return;
    }
    let rig = Rig::new("syntax-window-pending");
    let source = format!(
        "fn target() {{\n{}}}\nfn tail() {{}}\n",
        "                                                                \n"
            .repeat(12_000)
    );
    rig.file("large.rs", source.as_bytes());
    let busy = std::rc::Rc::new(std::cell::Cell::new((0, false)));
    super::observed_native_folds(&rig, &std::rc::Rc::default(), &busy);
    let host = rig.utilities();
    let vim = Editor::new();
    let held = vim.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui = reovim_rig::opened(
        &host,
        table,
        reovim_client::dev::Clip::none(),
        "",
        Some("large.rs"),
        None,
    )
    .unwrap();
    typed(&mut tui, ":set fdm=syntax<CR>");
    assert!(busy.get().0 > 0, "real exact syntax query must exercise Busy");
    for (round, keys) in ["zR", "zc", "za"].iter().enumerate() {
        let start = std::time::Instant::now();
        typed(&mut tui, keys);
        let _shown = frame(&mut tui);
        println!(
            concat!(
                "syntax_window_key round={} keys={} input_frame_ns={} ",
                "pending={} provider_busy={}"
            ),
            round,
            keys,
            start.elapsed().as_nanos(),
            vim.waiting(),
            busy.get().0
        );
    }
    typed(&mut tui, "<Esc>zRggA // input<Esc>");
    settle_window(&mut tui, &vim);
    assert!(vim.text().starts_with("fn target() { // input\n"));
    assert!(frame(&mut tui).lines[0].contains("// input"));
}

#[test]
#[ignore = "release-only pending syntax input-to-frame distribution"]
fn native_pending_fold_key_distributions() {
    let rig = Rig::new("syntax-window-distributions");
    let source =
        format!("fn target() {{ // seed\n{}}}\nfn tail() {{}}\n",
        "                                                                \n"
            .repeat(12_000));
    rig.file("large.rs", source.as_bytes());
    let busy = std::rc::Rc::new(std::cell::Cell::new((0, false)));
    super::observed_native_folds(&rig, &std::rc::Rc::default(), &busy);
    let host = rig.utilities();
    let vim = Editor::new();
    let held = vim.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui = reovim_rig::opened(
        &host,
        table,
        reovim_client::dev::Clip::none(),
        "",
        Some("large.rs"),
        None,
    )
    .unwrap();
    typed(&mut tui, ":set fdm=syntax<CR>");
    for class in ["zR", "zc", "za", "typing"] {
        distribution(&host, &mut tui, &vim, &busy, class);
    }
    typed(&mut tui, "<Esc>zR");
    settle_window(&mut tui, &vim);
    assert!(vim.text().starts_with("fn target() { // seed"));
}

fn distribution(
    host: &Host,
    tui: &mut Tui,
    vim: &Editor,
    busy: &std::cell::Cell<(usize, bool)>,
    class: &str,
) {
    let trace = std::env::var_os("REOVIM_FOLD_DIAGNOSTIC").is_some();
    let mut samples = Vec::new();
    for sample in 0..100 {
        typed(tui, "<Esc>zRggAx");
        if class != "typing" {
            typed(tui, "<Esc>");
        }
        assert!(vim.waiting(), "{class} sample={sample} was not pending");
        assert!(busy.get().1, "{class} sample={sample} provider was settled");
        let before = busy.get().0;
        let stages = trace.then(|| {
            (super::scheduled(), super::tree_work(host), parse_work(host))
        });
        let start = std::time::Instant::now();
        typed(tui, if class == "typing" { "y" } else { class });
        let keyed = start.elapsed().as_nanos();
        let _shown = frame(tui);
        let elapsed = start.elapsed().as_nanos();
        if let Some((schedule, work, parse)) = stages {
            let after = super::scheduled();
            let worked = super::tree_work(host);
            let parsed = parse_work(host);
            println!(
                concat!(
                    "pending_stage class={} sample={} keys_ns={} ",
                    "frame_ns={} cpu_ns={} schedule_wait_ns={} slices={} ",
                    "slice_ns={} query_ns={} fresh_ns={} incremental_ns={}"
                ),
                class,
                sample,
                keyed,
                elapsed - keyed,
                after.0 - schedule.0,
                after.1 - schedule.1,
                worked[0] - work[0],
                worked[1] - work[1],
                worked[2] - work[2],
                parsed[0] - parse[0],
                parsed[1] - parse[1]
            );
        }
        samples.push(elapsed);
        println!(
            concat!(
                "pending_key class={} sample={} frame_ns={} ",
                "busy_before={} busy_after={} pending={}"
            ),
            class,
            sample,
            elapsed,
            before,
            busy.get().0,
            vim.waiting()
        );
    }
    samples.sort_unstable();
    println!(
        "pending_key_distribution class={class} n=100 p99_ns={} max_ns={}",
        samples[98], samples[99]
    );
}

fn parse_work(host: &Host) -> [u64; 2] {
    use reovim_sdk::{cell, walk::ROOT};
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/module/syntax/perf").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let raw = String::from_utf8(ops::whole(&ctx, h).unwrap()).unwrap();
    ops::close(&ctx, h).unwrap();
    ["fresh_parse.total_ns", "incremental_parse.total_ns"].map(|name| {
        raw.lines()
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                (key == name).then(|| value.parse().unwrap())
            })
            .expect("parse counter is present")
    })
}
