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
    line: u64,
    maximum: u128,
    busy: usize,
}

impl Scene {
    fn new(injected: bool) -> Self {
        let rig = Rig::new("indent-frame");
        let corpus = include_str!(
            "../../../../../kernel/abi/tests/syntax/corpus/rust.rs"
        );
        let mut text = if injected { "```rust\n" } else { "" }.to_owned();
        text.push_str(concat!(
            "fn target() {\n    \n",
            "    let raw = r#\"first\ninside\nlast\"#;\n}\n"
        ));
        while text.len() < 80 * 1024 {
            text.push_str(corpus);
        }
        if injected {
            text.push_str("\n```\n");
        }
        let name = if injected { "indent.md" } else { "indent.rs" };
        rig.file(name, text.as_bytes());
        native(&rig);
        let (host, mut tui, vim) = editor(&rig, name);
        typed(&mut tui, if injected { "jj0A" } else { "j0A" });
        let ctx = host.own();
        let draft = tui.over().unwrap();
        let syntax = ops::lookup(&ctx, draft, "syntax").unwrap();
        let held = ctx.open(syntax, Rights::READ).unwrap();
        let line = if injected { 2 } else { 1 };
        println!("indent_fixture,injected={injected},bytes={}", text.len());
        Self { _rig: rig, host, tui, vim, held, line, maximum: 0, busy: 0 }
    }

    fn answer(&self, line: u64, width: u32) -> Result<view::Indent, Error> {
        let own = self.host.own();
        let mut ctx: &dyn Calls = &own;
        view::Call(&mut ctx, self.held).indent(view::IndentAt {
            line,
            width,
            tabstop: 8,
        })
    }

    fn sample(
        &mut self,
        key: Option<Key>,
        round: usize,
    ) -> Result<view::Indent, Error> {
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
        let result = self.answer(self.line, 4);
        let answered = std::time::Instant::now();
        let _frame = frame(&mut self.tui);
        let elapsed = start.elapsed().as_nanos();
        self.maximum = self.maximum.max(elapsed);
        println!(
            "indent_frame,{phase},{round},{elapsed},status={}",
            result.as_ref().map_or_else(|e| format!("{e:?}"), |_| "ok".into())
        );
        super::tree_schedule(80, phase, round, scheduled);
        println!(
            "indent_stages,{phase},{round},tui_ns={},indent_ns={},frame_ns={}",
            queried.duration_since(start).as_nanos(),
            answered.duration_since(queried).as_nanos(),
            elapsed - answered.duration_since(start).as_nanos()
        );
        let after = super::tree_work(&self.host);
        println!(
            "indent_work,{phase},{round},slices={},slice_ns={},query_ns={}",
            after[0] - work[0],
            after[1] - work[1],
            after[2] - work[2]
        );
        if result == Err(Error::Busy) {
            self.busy += 1;
        }
        result
    }
}

fn ready(scene: &mut Scene, key: Option<Key>, round: usize) -> view::Indent {
    let mut result = scene.sample(key, round);
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        if result != Err(Error::Busy) {
            return result.unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
        result = scene.sample(None, round);
    }
    panic!("indent failed to settle");
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = ops::close(&self.host.own(), self.held);
    }
}

#[test]
fn native_indent_follows_typed_drafts_across_busy_frames() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "indent::native_indent_follows_typed_drafts_across_busy_frames",
            &install(),
        );
        return;
    }
    for injected in [false, true] {
        let mut scene = Scene::new(injected);
        let before = ready(&mut scene, None, 0);
        assert_eq!(before.columns, 4);
        assert_eq!(scene.answer(scene.line, 2).unwrap().columns, 2);
        assert_eq!(scene.answer(scene.line + 2, 4).unwrap().columns, -1);
        let after = ready(&mut scene, Some(Key::Char('x')), 1);
        assert!(after.generation > before.generation);
        assert_eq!(after.columns, 4);
        assert!(scene.vim.text().contains("    x\n"));
        let removed = ready(&mut scene, Some(Key::Backspace), 2);
        assert!(removed.generation > after.generation);
        assert_eq!(removed.columns, 4);
        assert!(scene.vim.text().contains("    \n"));
        assert!(scene.busy > 0, "cold 80 KiB exact reads must exercise Busy");
    }
}

#[test]
#[ignore = "release-only 80 KiB exact-indent input-to-frame measurements"]
fn native_indent_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("indent::native_indent_frame_budget", &install());
        return;
    }
    let mut maximum = 0;
    for injected in [false, true] {
        let mut scene = Scene::new(injected);
        ready(&mut scene, None, 0);
        for round in 0..100 {
            let answer = ready(&mut scene, Some(Key::Char('x')), round * 2);
            assert_eq!(answer.columns, 4);
            let answer = ready(&mut scene, Some(Key::Backspace), round * 2 + 1);
            assert_eq!(answer.columns, 4);
        }
        maximum = maximum.max(scene.maximum);
        println!(
            "indent_bound,injected={injected},maximum_ns={}",
            scene.maximum
        );
    }
    assert!(maximum < 16_000_000, "exact-indent frame maximum {maximum} ns");
}
