//! Native syntax -> Client cache -> Vim -> TUI colour-screen journeys.

#[path = "syntax_background/mod.rs"]
mod background;

#[path = "syntax_background/binding.rs"]
mod binding;

#[path = "syntax_decorations/mod.rs"]
mod decorations;
#[path = "syntax_fences/mod.rs"]
mod fences;
#[path = "syntax_folds/mod.rs"]
mod folds;
#[path = "syntax_indent/mod.rs"]
mod indent;
#[path = "syntax_notices/mod.rs"]
mod notices;
#[path = "syntax_pairs/mod.rs"]
mod pairs;
#[path = "syntax_role/mod.rs"]
mod role;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Instant;

use reovim_client::dev::{Clip, Table};
use reovim_client::{Host, ROOT};
use reovim_client_tui::{Frame, Step, Tui};
use reovim_kernel_interface::{Booted, Calls, Driver, Hash, Rd, Reply, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, decode, log, ops, sgr};
use reovim_syntax_api::view;

struct Count {
    inner: Rc<dyn Driver>,
    queries: Rc<RefCell<Vec<view::Range>>>,
    record: bool,
    fold_busy: Rc<Cell<(usize, bool)>>,
    decorations: Rc<RefCell<Vec<view::Decorations>>>,
}

impl Driver for Count {
    fn open(&self, ctx: &dyn Calls, rd: Rd, rights: Rights) -> Reply<u64> {
        self.inner.open(ctx, rd, rights)
    }

    fn call(
        &self,
        ctx: &dyn Calls,
        h: u64,
        api: Hash,
        method: u16,
        input: &[u8],
    ) -> Reply<Vec<u8>> {
        if self.record && api == view::hash() && method == 0 {
            self.queries.borrow_mut().push(decode(input).unwrap());
        }
        let answer = self.inner.call(ctx, h, api, method, input);
        if api == view::hash() && method == 5 {
            let busy = matches!(
                answer,
                Reply::Ready(Err(reovim_kernel_interface::Error::Busy))
            );
            self.fold_busy
                .set((self.fold_busy.get().0 + usize::from(busy), busy));
        }
        if api == view::hash() && method == 7 {
            observed_decoration(&answer, &self.decorations);
        }
        answer
    }

    fn read(
        &self,
        ctx: &dyn Calls,
        h: u64,
        at: u64,
        len: usize,
    ) -> Reply<Vec<u8>> {
        self.inner.read(ctx, h, at, len)
    }

    fn watch(&self, ctx: &dyn Calls, rd: Rd, on: bool) -> Reply<()> {
        self.inner.watch(ctx, rd, on)
    }

    fn close(&self, ctx: &dyn Calls, h: u64) -> Reply<()> {
        self.inner.close(ctx, h)
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn native(rig: &Rig) -> Rc<RefCell<Vec<view::Range>>> {
    observed_native(rig, &Rc::default())
}

fn observed_decoration(
    reply: &Reply<Vec<u8>>,
    answers: &RefCell<Vec<view::Decorations>>,
) {
    if let Reply::Ready(Ok(bytes)) = reply {
        answers.borrow_mut().push(decode(bytes).unwrap());
    }
}

fn observed_native(
    rig: &Rig,
    decorations: &Rc<RefCell<Vec<view::Decorations>>>,
) -> Rc<RefCell<Vec<view::Range>>> {
    observed_native_folds(rig, decorations, &Rc::default())
}

fn observed_native_folds(
    rig: &Rig,
    decorations: &Rc<RefCell<Vec<view::Decorations>>>,
    busy: &Rc<Cell<(usize, bool)>>,
) -> Rc<RefCell<Vec<view::Range>>> {
    let (name, module, _) = binding::load(None, std::convert::identity);
    let queries = Rc::new(RefCell::new(Vec::new()));
    let drivers = module
        .drivers
        .into_iter()
        .map(|inner| {
            Rc::new(Count {
                inner,
                queries: queries.clone(),
                decorations: decorations.clone(),
                fold_busy: busy.clone(),
                record: std::env::var_os("REOVIM_PAINT_COUNT_OFF").is_none(),
            }) as Rc<dyn Driver>
        })
        .collect();
    rig.load(&name, Booted { module: module.module, drivers }).unwrap();
    queries
}

fn editor(rig: &Rig, file: &str) -> (Rc<Host>, Tui, Rc<Editor>) {
    let host = rig.host();
    let vim = Editor::new();
    let held = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), held.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some(file), None).unwrap();
    (host, tui, vim)
}

fn style(frame: &Frame, row: usize, at: usize) -> u64 {
    frame.runs[row]
        .iter()
        .rfind(|run| run.from <= at as u64 && run.to > at as u64)
        .map_or(0, |run| run.style)
}

fn colour(frame: &Frame, row: usize, word: &str, capture: &str) {
    let at = frame.lines[row].find(word).unwrap();
    assert_eq!(style(frame, row, at), sgr::capture(capture), "{word}");
    assert_ne!(style(frame, row, at), 0, "{word} must be coloured");
}

fn rust_and_live_insert() {
    let rig = Rig::new("syntax-rust-screen");
    rig.file("note.rs", b"fn main() { let s = \"hello\"; } // comment\nf\n");
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.rs");
    let original = frame(&mut tui);
    let original = settle(&mut tui, original);
    colour(&original, 0, "fn", "keyword");
    colour(&original, 0, "hello", "string");
    colour(&original, 0, "comment", "comment");
    assert_ne!(sgr::capture("keyword"), sgr::capture("string"));
    assert_ne!(sgr::capture("comment"), sgr::capture("string"));
    typed(&mut tui, "jAn named() {}");
    let live = frame(&mut tui);
    let live = settle(&mut tui, live);
    assert_eq!(live.lines[1], "fn named() {}");
    colour(&live, 1, "fn", "keyword");
    let ctx = host.own();
    let over = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0/over").unwrap();
    let server: Rd = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    assert!(ops::bytes(&ctx, server).unwrap().ends_with(b"\nf\n"));
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines[..2], original.lines[..2]);
    typed(&mut tui, "<C-r>");
    assert_eq!(frame(&mut tui).lines[1], "fn named() {}");
    typed(&mut tui, "gg0vl");
    let selected = frame(&mut tui);
    let selected = settle(&mut tui, selected);
    assert_eq!(
        style(&selected, 0, 0),
        sgr::capture("keyword") | sgr::look(sgr::SELECTION)
    );
}

#[test]
fn native_markdown_fence_preserves_syntax_looks() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("native_markdown_fence_preserves_syntax_looks", &install());
        return;
    }
    let rig = Rig::new("markdown-syntax-layers");
    rig.file(
        "note.md",
        b"```rust\nfn f() { let s = \"words\"; } // comment\n```\n",
    );
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.md");
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    tui.tick().unwrap();
    let first = frame(&mut tui);
    let screen = settle(&mut tui, first);
    let fence = sgr::look(sgr::FENCE);
    for (word, capture) in
        [("fn", "keyword"), ("words", "string"), ("comment", "comment")]
    {
        let at = screen.lines[1].find(word).unwrap();
        assert_eq!(
            style(&screen, 1, at),
            reovim_sdk::look::over(fence, sgr::capture(capture))
        );
    }
    let at = screen.lines[1].find("let").unwrap();
    assert_eq!(
        style(&screen, 1, at),
        reovim_sdk::look::over(fence, sgr::capture("keyword"))
    );
}

fn fipe_screen() {
    let rig = Rig::new("syntax-fipe-screen");
    rig.file(
        "note.fipe",
        concat!("pub message: String\n", "message = \"hello\"\n## comment\n")
            .as_bytes(),
    );
    native(&rig);
    let (_, mut tui, _) = editor(&rig, "note.fipe");
    let screen = frame(&mut tui);
    let screen = settle(&mut tui, screen);
    colour(&screen, 0, "pub", "keyword");
    colour(&screen, 1, "hello", "string");
    colour(&screen, 2, "comment", "comment");
}

fn viewport_cache() {
    let rig = Rig::new("syntax-scroll-screen");
    let text = "fn main() {}\n".repeat(70);
    rig.file("note.rs", text.as_bytes());
    let queries = native(&rig);
    let (_, mut tui, _) = editor(&rig, "note.rs");
    tui.frame(80, 6).unwrap();
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while Instant::now() < until {
        let step = tui.tick().unwrap();
        tui.frame(80, 6).unwrap();
        if step == Step::Same {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    queries.borrow_mut().clear();
    typed(&mut tui, "9j");
    let next = tui.frame(80, 6).unwrap();
    assert_eq!(
        queries.borrow().len(),
        1,
        "one new viewport query: {:?}",
        queries.borrow()
    );
    let asked = queries.borrow()[0].clone();
    let from = usize::try_from(asked.from).unwrap();
    let to = usize::try_from(asked.to).unwrap();
    assert_eq!(&text[from..to], "fn main() {}\n".repeat(5));
    colour(&next, 0, "fn", "keyword");
    typed(&mut tui, "gg");
    let first = tui.frame(80, 6).unwrap();
    assert_eq!(queries.borrow().as_slice(), &[asked], "revisit is local");
    colour(&first, 0, "fn", "keyword");
}

fn log_entries(host: &Host) -> Vec<log::Entry> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let bytes = ops::read(&ctx, h, 1, 1 << 20).unwrap();
    ops::close(&ctx, h).unwrap();
    log::parse(&bytes)
}

fn missing_parser_and_module() {
    let rig = Rig::new("syntax-missing-screen");
    rig.file("note.go", b"package main\n");
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.go");
    assert_eq!(frame(&mut tui).runs[0], []);
    typed(&mut tui, "A // edit");
    assert_eq!(frame(&mut tui).runs[0], []);
    assert_eq!(frame(&mut tui).runs[0], []);
    let entries = log_entries(&host);
    let mut missing = entries
        .iter()
        .filter(|entry| entry.text().contains("no usable parser for go"));
    assert_eq!(missing.next().expect("Go parser diagnostic").level, 6);
    assert!(missing.next().is_none(), "one missing-parser diagnostic");
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines[0], "package main");
    let rig = Rig::new("syntax-absent-screen");
    rig.file("note.rs", b"fn main() {}\n");
    let (_, mut tui, _) = editor(&rig, "note.rs");
    typed(&mut tui, "A // edit");
    assert_eq!(frame(&mut tui).lines[0], "fn main() {} // edit");
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines[0], "fn main() {}");
}

fn install() -> PathBuf {
    static SITE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    SITE.get_or_init(|| {
        let dir = root().join("target/syntax-paint");
        let status = Command::new(root().join("scripts/syntax-install.sh"))
            .args([
                "rust",
                "fipe",
                "markdown",
                "markdown_inline",
                "html",
                "python",
            ])
            .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
            .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
            .env(
                "REOVIM_SYNTAX_CACHE_DIR",
                root().join("target/syntax/sources"),
            )
            .status()
            .unwrap();
        assert!(status.success(), "install native syntax fixtures");
        dir
    })
    .clone()
}

fn subprocess(name: &str, dir: &Path) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--include-ignored", "--nocapture"])
        .env("REOVIM_PAINT_CHILD", "1")
        .env(
            "REOVIM_PERF_PROBES",
            std::env::var("REOVIM_PERF_PROBES")
                .unwrap_or_else(|_| "all".into()),
        )
        .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
        .status()
        .unwrap();
    assert!(status.success(), "native TUI subprocess");
}

#[test]
fn native_tui_colours_live_drafts_and_revisits_viewports() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_tui_colours_live_drafts_and_revisits_viewports",
            &install(),
        );
        return;
    }
    rust_and_live_insert();
    fipe_screen();
    injected_fences();
    pending_screen();
    failed_screen();
    failed_open_recovers();
    viewport_cache();
    missing_parser_and_module();
}

fn injected_fences() {
    let rig = Rig::new("syntax-fences-screen");
    rig.file(
        "note.md",
        b"# Fences\n\n```rust\nf\n```\n\n```html\n<p>hello</p>\n```\n",
    );
    native(&rig);
    let (_, mut tui, _) = editor(&rig, "note.md");
    let original = frame(&mut tui);
    let original = settle(&mut tui, original);
    colour(&original, 7, "p", "tag");
    typed(&mut tui, "3jA");
    typed(&mut tui, "n");
    let live = frame(&mut tui);
    let live = settle(&mut tui, live);
    assert_eq!(live.lines[3], "fn");
    colour(&live, 3, "fn", "keyword");
    typed(&mut tui, "<Esc>u");
    let undone = frame(&mut tui);
    let undone = settle(&mut tui, undone);
    assert_eq!(undone.lines[3], "f");
    colour(&undone, 7, "p", "tag");
}

fn answered(tui: &mut Tui, vim: &Editor) {
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while vim.waiting() {
        assert!(Instant::now() < until, "syntax did not answer");
        std::thread::sleep(std::time::Duration::from_millis(1));
        tui.tick().unwrap();
        frame(tui);
    }
}

fn settle(tui: &mut Tui, mut screen: Frame) -> Frame {
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while Instant::now() < until {
        if tui.tick().unwrap() == Step::Same {
            return screen;
        }
        screen = frame(tui);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("syntax redraw did not settle");
}

fn pending_screen() {
    let rig = Rig::new("syntax-pending-screen");
    let mut text = String::from("```rust\nf\n");
    while text.len() < 80 * 1024 {
        text.push_str(include_str!(
            "../../../../kernel/abi/tests/syntax/corpus/rust.rs"
        ));
    }
    text.push_str("```\n");
    rig.file("note.md", text.as_bytes());
    let queries = native(&rig);
    let (_, mut tui, _) = editor(&rig, "note.md");
    frame(&mut tui);
    typed(&mut tui, "jAn");
    let first = frame(&mut tui);
    let before = queries.borrow().len();
    assert_eq!(first.lines[1], "fn");
    assert_eq!(tui.tick().unwrap(), Step::Changed);
    let next = frame(&mut tui);
    assert!(queries.borrow().len() > before, "provisional answer not cached");
    let final_screen = settle(&mut tui, next);
    colour(&final_screen, 1, "fn", "keyword");
    let before = queries.borrow().len();
    frame(&mut tui);
    assert_eq!(queries.borrow().len(), before, "settled answer cached");
    assert_eq!(tui.tick().unwrap(), Step::Same);
}

fn failed_screen() {
    let rig = Rig::new("syntax-failed-screen");
    let initial = "```rust\nfn f() {}\n```\n";
    rig.file("note.md", initial.as_bytes());
    let queries = native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.md");
    frame(&mut tui);
    let invalid = "```rust\nfn f() {}\n```\n".repeat(257);
    draft_replace(&host, tui.over().unwrap(), initial.len(), &invalid);
    tui.tick().unwrap();
    let first = frame(&mut tui);
    settle(&mut tui, first);
    let before = queries.borrow().len();
    for _ in 0..10 {
        frame(&mut tui);
    }
    assert_eq!(queries.borrow().len(), before, "failed generation memoized");
    let failures = log_entries(&host)
        .into_iter()
        .filter(|entry| {
            entry.level == 4
                && entry.text().contains("syntax source=")
                && entry.text().contains("NoSpace")
        })
        .count();
    assert_eq!(failures, 1, "one warning for failed generation");
    draft_replace(
        &host,
        tui.over().unwrap(),
        invalid.len(),
        "```rust\nf\n```\n",
    );
    tui.tick().unwrap();
    let first = frame(&mut tui);
    settle(&mut tui, first);
    let own = host.own();
    let rd = ops::lookup(&own, tui.over().unwrap(), "tokens").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let mut ctx: &dyn Calls = &own;
    let recovered = view::Call(&mut ctx, h)
        .tokens(view::Range { from: 0, to: 14 })
        .unwrap();
    ops::close(&own, h).unwrap();
    assert!(recovered.settled);
    assert!(
        recovered
            .items
            .iter()
            .any(|c| { c.at == 8 && c.len == 1 && c.kind == "variable" })
    );
}

fn failed_open_recovers() {
    let rig = Rig::new("syntax-failed-open-screen");
    let invalid = "```rust\nfn f() {}\n```\n".repeat(257);
    rig.file("note.md", invalid.as_bytes());
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.md");
    frame(&mut tui);
    draft_replace(
        &host,
        tui.over().unwrap(),
        invalid.len(),
        "```rust\nfn f() {}\n```\n",
    );
    tui.tick().unwrap();
    let first = frame(&mut tui);
    let screen = settle(&mut tui, first);
    colour(&screen, 1, "fn", "keyword");
}

fn draft_replace(host: &Host, rd: Rd, len: usize, text: &str) {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    let h = ctx.open(rd, Rights::READ.union(Rights::WRITE)).unwrap();
    reovim_text_api::text::Call(&mut ctx, h)
        .replace(reovim_text_api::text::Edit {
            at: 0,
            len: len as u64,
            text: text.into(),
        })
        .unwrap();
    ops::close(ctx, h).unwrap();
}

fn sample(tui: &mut Tui, key: &str, highlighted: bool) -> Vec<u128> {
    coloured_sample(tui, key, highlighted, 0, 0)
}

#[test]
#[ignore = "release-only 40 KB input-to-coloured-frame measurement"]
fn native_insert_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("native_insert_frame_budget", &install());
        return;
    }
    let rig = Rig::new("syntax-frame-budget");
    let corpus =
        include_str!("../../../../kernel/abi/tests/syntax/corpus/rust.rs");
    let mut fixture = String::from("f\n");
    while fixture.len() + corpus.len() < 40 * 1024 {
        fixture.push_str(corpus);
    }
    fixture.push_str("//");
    fixture.extend(std::iter::repeat_n(' ', 40 * 1024 - fixture.len()));
    rig.file("note.rs", fixture.as_bytes());
    native(&rig);
    let (_, mut tui, _) = editor(&rig, "note.rs");
    frame(&mut tui);
    typed(&mut tui, "A");
    for _ in 0..10 {
        sample(&mut tui, "n", true);
        sample(&mut tui, "<BS>", false);
    }
    let mut probes = Vec::new();
    for _ in 0..1000 {
        let start = Instant::now();
        probes.push(start.elapsed().as_nanos());
    }
    probes.sort_unstable();
    println!(
        "clock probe ns p50={} p99={} max={}",
        probes[499], probes[989], probes[999]
    );
    let mut samples = Vec::new();
    for i in 0..200 {
        for (key, coloured) in [("n", true), ("<BS>", false)] {
            let frames = sample(&mut tui, key, coloured);
            println!("insert_settled,{i},{key},frames={}", frames.len());
            record_frames(&mut samples, frames, i, key);
        }
    }
    samples.sort_unstable();
    println!(
        "nanoseconds p50={} p95={} p99={} max={}",
        samples[samples.len().div_ceil(2) - 1],
        samples[(samples.len() * 95).div_ceil(100) - 1],
        samples[(samples.len() * 99).div_ceil(100) - 1],
        samples[samples.len() - 1]
    );
    assert!(*samples.last().unwrap() < 16_000_000, "16 ms frame limit");
}

#[test]
#[ignore = "release-only 40 KB injected-fence input-to-frame measurement"]
fn native_injected_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("native_injected_frame_budget", &install());
        return;
    }
    injected_budget(true);
}

#[test]
#[ignore = "release-only 40 KB large-fence frame timing"]
fn native_large_injected_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("native_large_injected_frame_budget", &install());
        return;
    }
    injected_budget(false);
}

fn injected_budget(split: bool) {
    let rig = Rig::new("syntax-injected-frame-budget");
    let mut fixture = String::from("```rust\nf\n");
    if split {
        fixture.push_str("```\n\n```rust\n");
    }
    let corpus =
        include_str!("../../../../kernel/abi/tests/syntax/corpus/rust.rs");
    let kib = std::env::var("REOVIM_INJECTED_KIB")
        .map_or(40, |value| value.parse::<usize>().unwrap());
    while fixture.len() + corpus.len() + 4 < kib * 1024 {
        fixture.push_str(corpus);
    }
    fixture.push_str("```\n");
    fixture.extend(std::iter::repeat_n(' ', kib * 1024 - fixture.len()));
    println!(
        "injected workload bytes={} split={split} append/backspace",
        fixture.len()
    );
    rig.file("note.md", fixture.as_bytes());
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "note.md");
    frame(&mut tui);
    typed(&mut tui, "jA");
    for _ in 0..10 {
        injected_sample(&mut tui, "n", true);
        injected_sample(&mut tui, "<BS>", false);
    }
    let mut probes = Vec::new();
    for _ in 0..1000 {
        let start = Instant::now();
        probes.push(start.elapsed().as_nanos());
    }
    probes.sort_unstable();
    println!(
        "injected clock probe ns p50={} p99={} max={}",
        probes[499], probes[989], probes[999]
    );
    let mut samples = Vec::new();
    for i in 0..200 {
        for (key, coloured) in [("n", true), ("<BS>", false)] {
            let frames = injected_sample(&mut tui, key, coloured);
            println!("injected_settled,{i},{key},frames={}", frames.len());
            record_frames(&mut samples, frames, i, key);
        }
    }
    samples.sort_unstable();
    println!(
        "injected nanoseconds p50={} p95={} p99={} max={}",
        samples[samples.len().div_ceil(2) - 1],
        samples[(samples.len() * 95).div_ceil(100) - 1],
        samples[(samples.len() * 99).div_ceil(100) - 1],
        samples[samples.len() - 1]
    );
    let own = host.own();
    let rd = cell::resolve(&own, ROOT, "/module/syntax/perf").unwrap();
    let h = own.open(rd, Rights::READ).unwrap();
    let counters = String::from_utf8(ops::whole(&own, h).unwrap()).unwrap();
    ops::close(&own, h).unwrap();
    println!("injected module counters\n{counters}");
    assert!(*samples.last().unwrap() < 16_000_000, "16 ms frame limit");
}

fn record_frames(
    samples: &mut Vec<u128>,
    frames: Vec<u128>,
    i: usize,
    key: &str,
) {
    for (index, elapsed) in frames.into_iter().enumerate() {
        println!("injected_sample,{i},{key},{index},{elapsed}");
        samples.push(elapsed);
    }
}

fn injected_sample(tui: &mut Tui, key: &str, highlighted: bool) -> Vec<u128> {
    coloured_sample(tui, key, highlighted, 1, sgr::capture("markup.raw.block"))
}

fn coloured_sample(
    tui: &mut Tui,
    key: &str,
    highlighted: bool,
    row: usize,
    plain_style: u64,
) -> Vec<u128> {
    let expected_style =
        if highlighted { sgr::capture("keyword") } else { plain_style };
    let start = Instant::now();
    typed(tui, key);
    let mut screen = frame(tui);
    let mut samples = vec![start.elapsed().as_nanos()];
    assert_eq!(screen.lines[row], if highlighted { "fn" } else { "f" });
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(1));
        let start = Instant::now();
        if tui.tick().unwrap() == Step::Same {
            assert_eq!(style(&screen, row, 0), expected_style);
            return samples;
        }
        screen = frame(tui);
        samples.push(start.elapsed().as_nanos());
        assert_eq!(screen.lines[row], if highlighted { "fn" } else { "f" });
    }
    panic!("parse did not settle");
}

#[test]
fn native_tree_objects_resume_over_the_shared_draft() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_tree_objects_resume_over_the_shared_draft",
            &install(),
        );
        return;
    }
    let cases = [
        ("note.rs", "fn one() { alpha(); beta(); }\n", "dif", "fn one() {  }"),
        ("note.rs", "fn one() { alpha(); }\nfn two() {}\n", "daf", ""),
        (
            "note.rs",
            "struct One { alpha: u8, beta: u8 }\n",
            "cicX<Esc>",
            "struct One { X }",
        ),
        (
            "note.rs",
            "fn f(alpha: u8, beta: u8) {}\n",
            "6lviad",
            "fn f(, beta: u8) {}",
        ),
        ("note.rs", "fn a() { fn b() { x(); } }\n", "18lvafafd", ""),
        ("note.rs", "fn a() { fn b() { x(); } }\n", "18l2daf", ""),
        ("note.md", "# Heading\n", "cicX<Esc>", "# X"),
        ("note.md", "# Heading\nnext\n", "dac", "next"),
        (
            "note.html",
            "<div><span>hello</span></div>\n",
            "12ldit",
            "<div><span></span></div>",
        ),
        (
            "note.rs",
            "fn f() { let x: Vec<T>; }\n",
            "19ldi<lt>",
            "fn f() { let x: Vec<>; }",
        ),
        (
            "note.rs",
            "fn f() { let x = a < 10; }\n",
            "18ldi<lt>",
            "fn f() { let x = a < 10; }",
        ),
        ("note.go", "a <word> b\n", "4ldi<lt>", "a <> b"),
    ];
    for (i, (name, text, keys, expected)) in cases.into_iter().enumerate() {
        tree_case(i, name, text, keys, expected);
    }
}

fn tree_case(i: usize, name: &str, text: &str, keys: &str, expected: &str) {
    let rig = Rig::new(&format!("tree-object-{i}"));
    rig.file(name, text.as_bytes());
    native(&rig);
    let (host, mut tui, vim) = editor(&rig, name);
    typed(&mut tui, keys);
    tree_line(&host, &mut tui, &vim, 0, expected);
}

fn tree_line(
    host: &Host,
    tui: &mut Tui,
    vim: &Editor,
    row: usize,
    expected: &str,
) {
    let mut screen = frame(tui);
    let until = Instant::now() + reovim_rig::DISK_WAIT;
    while Instant::now() < until {
        if !vim.waiting() && screen.lines[row] == expected {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        vim.poll_pairs(&host.own()).unwrap();
        tui.tick().unwrap();
        screen = frame(tui);
    }
    assert_eq!(screen.lines[row], expected);
}

fn scheduled() -> (u64, u64) {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap();
    let mut fields = stat.split_whitespace();
    (
        fields.next().unwrap().parse().unwrap(),
        fields.next().unwrap().parse().unwrap(),
    )
}

fn tree_schedule(size: usize, phase: &str, index: usize, before: (u64, u64)) {
    let after = scheduled();
    println!(
        "tree_schedule,{size},{phase},{index},{},{}",
        after.0 - before.0,
        after.1 - before.1
    );
}

fn tree_work(host: &Host) -> [u64; 3] {
    if !matches!(
        std::env::var("REOVIM_PERF_PROBES").as_deref(),
        Ok("all" | "parse")
    ) {
        return [0; 3];
    }
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/module/syntax/perf").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let text = String::from_utf8(ops::whole(&ctx, h).unwrap()).unwrap();
    ops::close(&ctx, h).unwrap();
    let mut values = [0; 3];
    for line in text.lines() {
        let (key, value) = line.split_once(' ').unwrap();
        let index = match key {
            "slice.attempts" => 0,
            "slice.total_ns" => 1,
            "query.total_ns" => 2,
            _ => continue,
        };
        values[index] = value.parse().unwrap();
    }
    values
}

fn tree_worked(
    host: &Host,
    before: [u64; 3],
    size: usize,
    phase: &str,
    i: usize,
) {
    let after = tree_work(host);
    let delta =
        [after[0] - before[0], after[1] - before[1], after[2] - before[2]];
    println!(
        "tree_work,{size},{phase},{i},slices={},slice_ns={},query_ns={}",
        delta[0], delta[1], delta[2]
    );
    assert!(delta[0] <= 1, "reads stacked parse slices in one frame");
}

fn tree_keys(
    host: &Host,
    tui: &mut Tui,
    size: usize,
    phase: &str,
    text: &str,
) -> Frame {
    let mut screen = frame(tui);
    for (i, key) in
        reovim_plugin_vim::notation::keys(text).unwrap().into_iter().enumerate()
    {
        let work = tree_work(host);
        let schedule = scheduled();
        let start = Instant::now();
        tui.key(key).unwrap();
        screen = frame(tui);
        let elapsed = start.elapsed().as_nanos();
        tree_schedule(size, phase, i, schedule);
        tree_worked(host, work, size, phase, i);
        println!("tree_frame,{size},{phase},{i},{elapsed}");
        assert!(elapsed < 16_000_000, "{phase} key {key:?}");
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    screen
}

#[test]
#[ignore = "release-only cold/typing/object input-to-frame measurements"]
fn native_tree_object_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess("native_tree_object_frame_budget", &install());
        return;
    }
    for size in [40, 80] {
        tree_budget(size);
    }
    let start = Instant::now();
    for _ in 0..1000 {
        let _ = scheduled();
    }
    println!("scheduler_probe,reads=1000,ns={}", start.elapsed().as_nanos());
}

fn tree_batch(
    host: &Host,
    tui: &mut Tui,
    size: usize,
    phase: &str,
    text: &str,
) -> Frame {
    let work = tree_work(host);
    let schedule = scheduled();
    let start = Instant::now();
    let ctx = host.own();
    let keyboard =
        cell::resolve(&ctx, reovim_client::SELF, "dev/input/keyboard").unwrap();
    let codes = reovim_plugin_vim::notation::keys(text)
        .unwrap()
        .into_iter()
        .flat_map(|key| key.code().to_le_bytes())
        .collect();
    ops::put(&ctx, keyboard, codes).unwrap();
    tui.tick().unwrap();
    let screen = frame(tui);
    let elapsed = start.elapsed().as_nanos();
    tree_schedule(size, phase, 0, schedule);
    tree_worked(host, work, size, phase, 0);
    println!("tree_frame,{size},{phase},batch,{elapsed}");
    assert!(elapsed < 16_000_000);
    screen
}

fn tree_ready(
    host: &Host,
    tui: &mut Tui,
    vim: &Editor,
    size: usize,
    phase: &str,
    mut screen: Frame,
    expected: &str,
) -> Frame {
    let row = usize::from(size == 80);
    let mut coloured = None;
    let mut operator = None;
    for i in 0..1000 {
        if screen.runs.iter().any(|runs| !runs.is_empty()) {
            coloured.get_or_insert(i);
        }
        if !vim.waiting() && screen.lines[row] == expected {
            operator.get_or_insert(i);
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
        let work = tree_work(host);
        let schedule = scheduled();
        let start = Instant::now();
        let step = tui.tick().unwrap();
        screen = frame(tui);
        let elapsed = start.elapsed().as_nanos();
        tree_schedule(size, phase, i, schedule);
        tree_worked(host, work, size, phase, i);
        println!("tree_frame,{size},{phase},{i},{elapsed}");
        assert!(elapsed < 16_000_000);
        if let Some(completed) = operator
            && step == Step::Same
        {
            println!(
                "tree_bound,{size},{phase},colour={},operator={},settled={}",
                coloured.unwrap(),
                completed,
                i + 1
            );
            return screen;
        }
    }
    panic!("tree object or parse did not settle");
}

fn tree_budget(size: usize) {
    let corpus =
        include_str!("../../../../kernel/abi/tests/syntax/corpus/rust.rs");
    let rig = Rig::new(&format!("tree-frame-{size}"));
    let mut text = if size == 80 {
        String::from("```rust\nfn target() { alpha(); }\n")
    } else {
        String::from("fn target() { alpha(); }\n")
    };
    let closing = if size == 80 { "\n```\n" } else { "\n" };
    let capacity = size * 1024 - closing.len();
    while text.len() + corpus.len() + 2 < capacity {
        text.push_str(corpus);
    }
    text.push_str("//");
    text.extend(std::iter::repeat_n(' ', capacity - text.len()));
    text.push_str(closing);
    assert_eq!(text.len(), size * 1024);
    println!("tree_fixture,{size},bytes={}", text.len());
    let name = if size == 80 { "note.md" } else { "note.rs" };
    rig.file(name, text.as_bytes());
    native(&rig);
    rig.file("warm.txt", b"warm\n");
    let host = rig.utilities();
    let vim = Editor::new();
    let held = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("warm.txt"), None).unwrap();
    frame(&mut tui);
    let cold = tree_keys(
        &host,
        &mut tui,
        size,
        "cold_open",
        &format!(":edit {name}<CR>"),
    );
    if size == 80 {
        assert!(cold.runs.iter().all(Vec::is_empty));
    }
    let request =
        if size == 80 { "jdifA // queued<Esc>" } else { "difA // queued<Esc>" };
    let screen = tree_batch(&host, &mut tui, size, "early_request", request);
    assert!(vim.waiting(), "cold object must wait for its queries");
    tree_ready(
        &host,
        &mut tui,
        &vim,
        size,
        "early_resume",
        screen,
        "fn target() {  } // queued",
    );
    tree_keys(&host, &mut tui, size, "insert", "0f{a");
    let row = usize::from(size == 80);
    for i in 0..200 {
        let work = tree_work(&host);
        let schedule = scheduled();
        let start = Instant::now();
        typed(&mut tui, "x");
        let screen = frame(&mut tui);
        let elapsed = start.elapsed().as_nanos();
        tree_schedule(size, "typing", i, schedule);
        tree_worked(&host, work, size, "typing", i);
        println!("tree_frame,{size},typing,{i},{elapsed}");
        assert!(elapsed < 16_000_000);
        assert!(!screen.runs[row].is_empty(), "typing retains colours");
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    let screen = if size == 80 {
        let screen = tree_batch(
            &host,
            &mut tui,
            size,
            "edited_request",
            "x<Esc>difA // after<Esc>",
        );
        assert!(vim.waiting(), "edited fence object must wait for its parse");
        screen
    } else {
        tree_keys(&host, &mut tui, size, "finish_insert", "<Esc>");
        let screen = frame(&mut tui);
        settle(&mut tui, screen);
        tree_batch(&host, &mut tui, size, "settled_dif", "dif");
        assert!(!vim.waiting(), "settled dif completes in its key's frame");
        tree_keys(&host, &mut tui, size, "append", "A // after<Esc>")
    };
    tree_ready(
        &host,
        &mut tui,
        &vim,
        size,
        "final_resume",
        screen,
        "fn target() {  } // queued // after",
    );
    let draft = tui.over().unwrap();
    let final_text =
        String::from_utf8(ops::bytes(&host.own(), draft).unwrap()).unwrap();
    assert!(final_text.contains("fn target() {  } // queued // after"));
}

#[test]
fn native_tree_wait_cancel_does_not_apply_a_later_parse() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_tree_wait_cancel_does_not_apply_a_later_parse",
            &install(),
        );
        return;
    }
    for cancel in ["<Esc>", "<C-c>"] {
        cancel_tree(cancel);
    }
}

fn cancel_tree(cancel: &str) {
    let rig = Rig::new("tree-cancel");
    let mut text = String::from("```rust\nfn target() { alpha(); }\n");
    while text.len() < 80 * 1024 {
        text.push_str(include_str!(
            "../../../../kernel/abi/tests/syntax/corpus/rust.rs"
        ));
    }
    text.push_str("```\n");
    rig.file("note.md", text.as_bytes());
    native(&rig);
    let host = rig.host();
    let vim = Editor::new();
    let held = vim.clone();
    let table: Table = Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some("note.md"), None).unwrap();
    typed(&mut tui, "jdif");
    assert!(vim.waiting(), "cold operator must yield");
    typed(&mut tui, cancel);
    assert!(!vim.waiting());
    let first = frame(&mut tui);
    settle(&mut tui, first);
    let draft = tui.over().unwrap();
    assert_eq!(ops::bytes(&host.own(), draft).unwrap(), text.as_bytes());
}

#[test]
fn native_macro_resumes_queued_keys_and_keeps_one_undo() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_macro_resumes_queued_keys_and_keeps_one_undo",
            &install(),
        );
        return;
    }
    let rig = Rig::new("tree-macro");
    let mut text = String::from("```rust\nfn target() { alpha(); }\n");
    while text.len() < 80 * 1024 {
        text.push_str(include_str!(
            "../../../../kernel/abi/tests/syntax/corpus/rust.rs"
        ));
    }
    text.push_str("```\n");
    rig.file("note.md", text.as_bytes());
    native(&rig);
    let (host, mut tui, vim) = editor(&rig, "note.md");
    typed(&mut tui, "jqadifA // macro<Esc>q");
    tree_line(&host, &mut tui, &vim, 1, "fn target() {  } // macro");
    typed(&mut tui, "uu");
    tree_line(&host, &mut tui, &vim, 1, "fn target() { alpha(); }");
    typed(&mut tui, "@a");
    tree_line(&host, &mut tui, &vim, 1, "fn target() {  } // macro");
    typed(&mut tui, "u");
    tree_line(&host, &mut tui, &vim, 1, "fn target() { alpha(); }");
}

#[test]
fn native_query_refusal_keeps_accepted_text_and_the_editor() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_query_refusal_keeps_accepted_text_and_the_editor",
            &install(),
        );
        return;
    }
    let rig = Rig::new("tree-refused");
    let text = "// a comment\n".repeat(4200);
    rig.file("note.rs", text.as_bytes());
    native(&rig);
    let (host, mut tui, vim) = editor(&rig, "note.rs");
    typed(&mut tui, "A x<Esc>0dif");
    answered(&mut tui, &vim);
    assert_eq!(reovim_rig::said(&mut tui), "Syntax query limit reached");
    let expected = text.replacen("// a comment", "// a comment x", 1);
    assert_eq!(
        ops::bytes(&host.own(), tui.over().unwrap()).unwrap(),
        expected.as_bytes()
    );
    typed(&mut tui, "A!<Esc>");
    assert_eq!(frame(&mut tui).lines[0], "// a comment x!");
}

#[test]
fn native_wait_rejects_an_answer_for_an_externally_changed_draft() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "native_wait_rejects_an_answer_for_an_externally_changed_draft",
            &install(),
        );
        return;
    }
    let rig = Rig::new("tree-draft-changed");
    let old = "fn one() { alpha(); }\n";
    let new = "fn two() { bravo(); }\n";
    rig.file("note.rs", old.as_bytes());
    native(&rig);
    let (host, mut tui, vim) = editor(&rig, "note.rs");
    typed(&mut tui, "dif");
    assert!(vim.waiting());
    draft_replace(&host, tui.over().unwrap(), old.len(), new);
    answered(&mut tui, &vim);
    assert_eq!(reovim_rig::said(&mut tui), "Syntax changed; command cancelled");
    assert_eq!(
        ops::bytes(&host.own(), tui.over().unwrap()).unwrap(),
        new.as_bytes()
    );
    assert_eq!(frame(&mut tui).lines[0], "fn two() { bravo(); }");
}
