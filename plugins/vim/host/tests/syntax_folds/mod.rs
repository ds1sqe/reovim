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
    for _ in 0..2000 {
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
