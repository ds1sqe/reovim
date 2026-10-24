//! Native syntax -> Client cache -> Vim -> TUI colour-screen journeys.

use std::cell::RefCell;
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
        self.inner.call(ctx, h, api, method, input)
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
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let (name, module) = reovim_kernel_abi::load(&path).unwrap();
    let queries = Rc::new(RefCell::new(Vec::new()));
    let drivers = module
        .drivers
        .into_iter()
        .map(|inner| {
            Rc::new(Count {
                inner,
                queries: queries.clone(),
                record: std::env::var_os("REOVIM_PAINT_COUNT_OFF").is_none(),
            }) as Rc<dyn Driver>
        })
        .collect();
    rig.load(&name, Booted { module: module.module, drivers }).unwrap();
    queries
}

fn editor(rig: &Rig, file: &str) -> (Rc<Host>, Tui) {
    let host = rig.host();
    let vim = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), vim.booted())));
    let tui = opened(&host, table, Clip::none(), "", Some(file), None).unwrap();
    (host, tui)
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
    let (host, mut tui) = editor(&rig, "note.rs");
    let original = frame(&mut tui);
    colour(&original, 0, "fn", "keyword");
    colour(&original, 0, "hello", "string");
    colour(&original, 0, "comment", "comment");
    assert_ne!(sgr::capture("keyword"), sgr::capture("string"));
    assert_ne!(sgr::capture("comment"), sgr::capture("string"));
    typed(&mut tui, "jAn named() {}");
    let live = frame(&mut tui);
    assert_eq!(live.lines[1], "fn named() {}");
    colour(&live, 1, "fn", "keyword");
    let ctx = host.own();
    let over = cell::resolve(&ctx, ROOT, "/self/dev/buffers/0/over").unwrap();
    let server: Rd = decode(&ops::bytes(&ctx, over).unwrap()).unwrap();
    assert!(ops::bytes(&ctx, server).unwrap().ends_with(b"\nf\n"));
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines, original.lines);
    typed(&mut tui, "<C-r>");
    assert_eq!(frame(&mut tui).lines[1], "fn named() {}");
    typed(&mut tui, "gg0vl");
    let selected = frame(&mut tui);
    assert_eq!(style(&selected, 0, 0), sgr::look(sgr::SELECTION));
}

fn fipe_screen() {
    let rig = Rig::new("syntax-fipe-screen");
    rig.file(
        "note.fipe",
        concat!("pub message: String\n", "message = \"hello\"\n## comment\n")
            .as_bytes(),
    );
    native(&rig);
    let (_, mut tui) = editor(&rig, "note.fipe");
    let screen = frame(&mut tui);
    colour(&screen, 0, "pub", "keyword");
    colour(&screen, 1, "hello", "string");
    colour(&screen, 2, "comment", "comment");
}

fn viewport_cache() {
    let rig = Rig::new("syntax-scroll-screen");
    let text = "fn main() {}\n".repeat(70);
    rig.file("note.rs", text.as_bytes());
    let queries = native(&rig);
    let (_, mut tui) = editor(&rig, "note.rs");
    tui.frame(80, 6).unwrap();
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
    assert_eq!(asked.to - asked.from, 5 * 13 - 1);
    colour(&next, 0, "fn", "keyword");
    typed(&mut tui, "gg");
    let first = tui.frame(80, 6).unwrap();
    assert_eq!(queries.borrow().as_slice(), &[asked], "revisit is local");
    colour(&first, 0, "fn", "keyword");
}

fn warnings(host: &Host) -> Vec<log::Entry> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let bytes = ops::read(&ctx, h, 1, 1 << 20).unwrap();
    ops::close(&ctx, h).unwrap();
    log::parse(&bytes).into_iter().filter(|e| e.level == 4).collect()
}

fn missing_parser_and_module() {
    let rig = Rig::new("syntax-missing-screen");
    rig.file("note.go", b"package main\n");
    native(&rig);
    let (host, mut tui) = editor(&rig, "note.go");
    assert_eq!(frame(&mut tui).runs[0], []);
    typed(&mut tui, "A // edit");
    assert_eq!(frame(&mut tui).runs[0], []);
    assert_eq!(frame(&mut tui).runs[0], []);
    let entries = warnings(&host);
    assert_eq!(entries.len(), 1, "one missing-parser diagnostic");
    assert!(entries[0].text().contains("no usable parser for go"));
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines[0], "package main");
    let rig = Rig::new("syntax-absent-screen");
    rig.file("note.rs", b"fn main() {}\n");
    let (_, mut tui) = editor(&rig, "note.rs");
    typed(&mut tui, "A // edit");
    assert_eq!(frame(&mut tui).lines[0], "fn main() {} // edit");
    typed(&mut tui, "<Esc>u");
    assert_eq!(frame(&mut tui).lines[0], "fn main() {}");
}

fn install() -> PathBuf {
    let dir = root().join("target/syntax-paint");
    let status = Command::new(root().join("scripts/syntax-install.sh"))
        .args(["rust", "fipe", "markdown", "markdown_inline", "html"])
        .env("REOVIM_SYNTAX_MODULE", dir.join("syntax.rvm"))
        .env("REOVIM_SYNTAX_PARSER_DIR", dir.join("site/parser"))
        .env("REOVIM_SYNTAX_CACHE_DIR", root().join("target/syntax/sources"))
        .status()
        .unwrap();
    assert!(status.success(), "install native syntax fixtures");
    dir
}

fn subprocess(name: &str, dir: &Path) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--include-ignored", "--nocapture"])
        .env("REOVIM_PAINT_CHILD", "1")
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
    let (_, mut tui) = editor(&rig, "note.md");
    let original = frame(&mut tui);
    colour(&original, 7, "p", "tag");
    typed(&mut tui, "3jA");
    typed(&mut tui, "n");
    let live = frame(&mut tui);
    assert_eq!(live.lines[3], "fn");
    colour(&live, 3, "fn", "keyword");
    typed(&mut tui, "<Esc>u");
    let undone = frame(&mut tui);
    assert_eq!(undone.lines[3], "f");
    colour(&undone, 7, "p", "tag");
}

fn settle(tui: &mut Tui, mut screen: Frame) -> Frame {
    for _ in 0..1000 {
        if tui.tick().unwrap() == Step::Same {
            return screen;
        }
        screen = frame(tui);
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
    let (_, mut tui) = editor(&rig, "note.md");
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
    let (host, mut tui) = editor(&rig, "note.md");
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
    let failures = warnings(&host)
        .into_iter()
        .filter(|entry| {
            entry.text().contains("syntax source=")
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
    let (host, mut tui) = editor(&rig, "note.md");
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

fn sample(tui: &mut Tui, key: &str, highlighted: bool) -> u128 {
    let start = Instant::now();
    typed(tui, key);
    let screen = frame(tui);
    let elapsed = start.elapsed().as_nanos();
    assert_eq!(screen.lines[0], if highlighted { "fn" } else { "f" });
    assert_eq!(
        style(&screen, 0, 0),
        if highlighted { sgr::capture("keyword") } else { 0 }
    );
    elapsed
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
    let (_, mut tui) = editor(&rig, "note.rs");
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
            let elapsed = sample(&mut tui, key, coloured);
            println!("sample,{i},{key},{elapsed}");
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    println!(
        "nanoseconds p50={} p95={} p99={} max={}",
        samples[199], samples[379], samples[395], samples[399]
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
    let (host, mut tui) = editor(&rig, "note.md");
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
    let start = Instant::now();
    typed(tui, key);
    let screen = frame(tui);
    let mut samples = vec![start.elapsed().as_nanos()];
    assert_eq!(screen.lines[1], if highlighted { "fn" } else { "f" });
    let mut screen = screen;
    for _ in 0..1000 {
        let start = Instant::now();
        if tui.tick().unwrap() == Step::Same {
            break;
        }
        screen = frame(tui);
        samples.push(start.elapsed().as_nanos());
        assert_eq!(screen.lines[1], if highlighted { "fn" } else { "f" });
    }
    assert_eq!(tui.tick().unwrap(), Step::Same, "parse settled");
    assert_eq!(
        style(&screen, 1, 0),
        if highlighted {
            sgr::capture("keyword")
        } else {
            sgr::capture("markup.raw.block")
        }
    );
    samples
}
