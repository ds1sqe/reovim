//! Real Language facts through the public looks and window contracts.

mod common;

use reovim_client::{
    Host,
    dev::{Clip, Table},
};
use reovim_client_api::{draft, looks, windows::windows};
use reovim_client_tui::Tui;
use reovim_kernel_interface::{Calls, Error, Handle, Rd, Rights};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, frame, opened, typed};
use reovim_sdk::{cell, ops, sgr, walk::ROOT};
use reovim_syntax_api::view;
use std::{fmt::Write as _, rc::Rc, time::Duration};

fn scene(name: &str, file: &str, source: &str) -> (Rig, Rc<Host>, Tui) {
    scene_with_debug(name, file, source, false)
}

fn scene_with_debug(
    name: &str,
    file: &str,
    source: &str,
    debug: bool,
) -> (Rig, Rc<Host>, Tui) {
    let rig = Rig::new(name);
    rig.file(file, source.as_bytes());
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let (name, module) =
        reovim_kernel_abi::load_with_jobs(&path, None).unwrap();
    rig.load(&name, module).unwrap();
    let host = rig.utilities();
    let plugin = reovim_plugin_rainbow::boot();
    host.load("rainbow", plugin.module, plugin.drivers).unwrap();
    if debug {
        let ctx = host.own();
        let level = cell::resolve(&ctx, ROOT, "/sys/loglevel").unwrap();
        ops::put(&ctx, level, b"debug".to_vec()).unwrap();
    }
    let editor = Editor::new();
    let table: Table = Box::new(move |_| Some(("vim".into(), editor.booted())));
    let mut tui =
        opened(&host, table, Clip::none(), "", Some(file), None).unwrap();
    frame(&mut tui);
    (rig, host, tui)
}

fn window(host: &Host, id: u64) -> Rd {
    cell::resolve(&host.own(), ROOT, &format!("/self/dev/windows/{id}"))
        .unwrap()
}

fn runs(host: &Host, tui: &mut Tui, id: u64, len: usize) -> Vec<looks::Look> {
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/rainbow/0/looks").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let range =
        looks::Range { from: 0, to: len as u64, window: window(host, id) };
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        tui.tick().unwrap();
        frame(tui);
        let answer = looks::Call(&mut (&ctx as &dyn Calls), h)
            .runs(range.clone())
            .unwrap();
        if answer.settled {
            ops::close(&ctx, h).unwrap();
            return answer.items;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("rainbow did not settle");
}

fn at(source: &str, needle: &str) -> u64 {
    source.find(needle).unwrap() as u64
}

fn style(items: &[looks::Look], at: u64) -> Option<u64> {
    items.iter().find(|v| v.from == at).map(|v| v.style)
}

fn keyword_ready(
    ctx: &dyn Calls,
    syntax: Handle,
    len: usize,
) -> Result<bool, Error> {
    let mut calls = ctx;
    let tokens = view::Call(&mut calls, syntax)
        .tokens(view::Range { from: 0, to: len as u64 })?;
    if tokens.settled {
        assert!(tokens.items.iter().any(|capture| capture.kind == "keyword"));
    }
    Ok(tokens.settled)
}

#[test]
fn unchanged_reload_recovers_rainbow_after_parser_install() {
    let name = "unchanged_reload_recovers_rainbow_after_parser_install";
    if common::parent_missing_rust(name) {
        return;
    }
    let parser_dir = std::env::var("REOVIM_SYNTAX_PARSER_DIR").unwrap();
    let target = std::path::Path::new(&parser_dir).join("rust.so");
    assert!(!target.exists(), "private parser starts absent");
    let source = "fn f() { let x = [1]; }\n";
    let (_rig, host, mut tui) = scene_with_debug(name, "one.rs", source, true);
    let ctx = host.own();
    let windows = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(windows, Rights::READ).unwrap();
    let before = windows::Call(&mut (&ctx as &dyn Calls), h)
        .facts(window(&host, 0))
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert!(!before.segments.is_empty(), "visible source is laid out");
    assert_eq!(runs(&host, &mut tui, 0, source.len()), Vec::new());
    assert_eq!(runs(&host, &mut tui, 0, source.len()), Vec::new());
    let plain = frame(&mut tui);
    let screen_style = |frame: &reovim_client_tui::Frame| {
        frame.runs[0]
            .iter()
            .rev()
            .find(|run| run.from == 0 && run.to > 0)
            .map_or(0, |run| run.style)
    };
    assert_ne!(screen_style(&plain), sgr::capture("keyword"));
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let h = ctx.open(log, Rights::READ).unwrap();
    let messages = ops::read(&ctx, h, 0, 65536).unwrap();
    ops::close(&ctx, h).unwrap();
    let entries = reovim_sdk::log::parse(&messages);
    let rainbow = entries
        .iter()
        .filter(|entry| entry.text().starts_with("rainbow:"))
        .count();
    assert_eq!(rainbow, 1, "rainbow refusal once; log: {entries:?}");

    let parser = std::env::var("REOVIM_RAINBOW_PARSER_SOURCE").unwrap();
    std::fs::copy(parser, target).unwrap();
    let h = ctx.open(before.over, Rights::READ | Rights::WRITE).unwrap();
    draft::Call(&mut (&ctx as &dyn Calls), h).reload().unwrap();
    ops::close(&ctx, h).unwrap();
    let syntax = ops::lookup(&ctx, before.over, "syntax").unwrap();
    let h = ctx.open(syntax, Rights::READ).unwrap();
    let mut settled = false;
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        tui.tick().unwrap();
        frame(&mut tui);
        let ready =
            keyword_ready(&ctx, h, source.len()).unwrap_or_else(|error| {
                assert_eq!(error, Error::Busy, "native parser recovery");
                false
            });
        if ready {
            settled = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    ops::close(&ctx, h).unwrap();
    assert!(settled, "native syntax did not settle after parser install");
    let colored = frame(&mut tui);
    assert_eq!(screen_style(&colored), sgr::capture("keyword"));
    let h = ctx.open(windows, Rights::READ).unwrap();
    let after = windows::Call(&mut (&ctx as &dyn Calls), h)
        .facts(window(&host, 0))
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(after.over, before.over);
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.segments, before.segments);
    let painted = runs(&host, &mut tui, 0, source.len());
    assert_eq!(style(&painted, at(source, "{")), Some(sgr::RAINBOW1));
}

#[test]
fn rust_brackets_exclude_strings_comments_and_comparisons() {
    let name = "rust_brackets_exclude_strings_comments_and_comparisons";
    if common::parent(name) {
        return;
    }
    let source = concat!(
        "fn f() {\n let x = [((1))];\n let s = \"[{}]\";\n",
        " let v: Vec<Vec<u8>> = Vec::new();\n",
        " // ()[]{}\n let b = 1 < 2;\n}\n",
    );
    let (_rig, host, mut tui) = scene(name, "one.rs", source);
    let items = runs(&host, &mut tui, 0, source.len());
    assert_eq!(style(&items, at(source, "{")), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, at(source, "[((")), Some(sgr::RAINBOW2));
    assert_eq!(style(&items, at(source, "((1")), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, at(source, "(1")), Some(sgr::RAINBOW4));
    assert_eq!(style(&items, at(source, ")];")), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, at(source, "<Vec")), Some(sgr::RAINBOW2));
    assert_eq!(style(&items, at(source, "<u8")), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, at(source, ">>")), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, at(source, ">>") + 1), Some(sgr::RAINBOW2));
    for needle in ["[{}]", "{}]", "// ()", "< 2"] {
        let position = at(source, needle) + u64::from(needle == "// ()") * 3;
        assert_eq!(style(&items, position), None, "{needle}");
    }
}

#[test]
fn json_mid_nesting_two_windows_toggle_and_edit_preserve_source() {
    let name = "json_mid_nesting_two_windows_toggle_and_edit_preserve_source";
    if common::parent(name) {
        return;
    }
    let source = format!(
        "{{\n \"a\": [\n{}  {{\"b\": [1]}}\n ]\n}}\n",
        "  1,\n".repeat(70)
    );
    let (_rig, host, mut tui) = scene(name, "one.json", &source);
    typed(&mut tui, "73G");
    let items = runs(&host, &mut tui, 0, source.len());
    let object = at(&source, "{\"b\"");
    assert_eq!(style(&items, object), Some(sgr::RAINBOW3));
    assert_eq!(style(&items, at(&source, "[1]")), Some(sgr::RAINBOW4));
    typed(&mut tui, "75G");
    let bottom = runs(&host, &mut tui, 0, source.len());
    assert_eq!(
        style(&bottom, source.rfind('}').unwrap() as u64),
        Some(sgr::RAINBOW1)
    );
    typed(&mut tui, "73G");
    typed(&mut tui, "<C-w>v:set norainbowbrackets<CR>");
    assert_eq!(runs(&host, &mut tui, 1, source.len()), Vec::new());
    assert_eq!(
        style(&runs(&host, &mut tui, 0, source.len()), object),
        Some(sgr::RAINBOW3)
    );
    typed(&mut tui, ":set rainbowbrackets<CR>");
    assert_eq!(
        style(&runs(&host, &mut tui, 1, source.len()), object),
        Some(sgr::RAINBOW3)
    );
    typed(&mut tui, "i <Esc>u");
    assert_eq!(
        style(&runs(&host, &mut tui, 1, source.len()), object),
        Some(sgr::RAINBOW3)
    );
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
    let h = ctx.open(rd, Rights::READ).unwrap();
    let facts = windows::Call(&mut (&ctx as &dyn Calls), h)
        .facts(window(&host, 1))
        .unwrap();
    ops::close(&ctx, h).unwrap();
    assert_eq!(ops::bytes(&ctx, facts.over).unwrap(), source.as_bytes());
}

#[test]
fn markdown_rust_fence_does_not_seed_host_brackets() {
    let name = "markdown_rust_fence_does_not_seed_host_brackets";
    if common::parent(name) {
        return;
    }
    let source = "[host { (\n\n```rust\nfn f() {\n let x = [1];\n}\n```\n";
    let (_rig, host, mut tui) = scene(name, "one.md", source);
    typed(&mut tui, "4G");
    let items = runs(&host, &mut tui, 0, source.len());
    assert_eq!(style(&items, at(source, "()")), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, at(source, "[1]")), Some(sgr::RAINBOW2));
}

#[test]
fn retheme_changes_resolved_bracket_color_with_identical_semantic_runs() {
    use reovim_client_api::chrome::theme;
    use reovim_sdk::look;
    let name =
        "retheme_changes_resolved_bracket_color_with_identical_semantic_runs";
    if common::parent(name) {
        return;
    }
    let source = "fn f() { let x = [1]; }\n";
    let (_rig, host, mut tui) = scene(name, "one.rs", source);
    let before = runs(&host, &mut tui, 0, source.len());
    let old = frame(&mut tui);
    let ctx = host.own();
    let rd = cell::resolve(&ctx, ROOT, "/self/dev/theme").unwrap();
    let h = ctx.open(rd, Rights::WRITE).unwrap();
    let color = look::fg(look::rgb(230, 20, 30));
    theme::Call(&mut (&ctx as &dyn Calls), h)
        .set(theme::Theme {
            name: "test".into(),
            captures: Vec::new(),
            meanings: vec![theme::Entry {
                name: "rainbow1".into(),
                style: color,
            }],
        })
        .unwrap();
    ops::close(&ctx, h).unwrap();
    let after = runs(&host, &mut tui, 0, source.len());
    assert_eq!(before, after);
    let new = frame(&mut tui);
    let resolved = |frame: &reovim_client_tui::Frame| {
        frame.runs[0]
            .iter()
            .rev()
            .find(|run| run.from <= 4 && run.to > 4)
            .unwrap()
            .style
    };
    assert_ne!(resolved(&old), resolved(&new));
    assert_eq!(resolved(&new), color);
}

#[test]
fn malformed_and_depth_overflow_have_a_safe_bounded_prefix() {
    let name = "malformed_and_depth_overflow_have_a_safe_bounded_prefix";
    if common::parent(name) {
        return;
    }
    let source = format!("{}0{}\n", "[".repeat(65), "]".repeat(65));
    let (_rig, host, mut tui) = scene(name, "one.json", &source);
    let items = runs(&host, &mut tui, 0, source.len());
    assert_eq!(style(&items, 0), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, 63), Some(sgr::RAINBOW4));
    assert_eq!(style(&items, 64), None);
    assert!(!items.iter().any(|v| v.from >= 64));
    typed(&mut tui, "ggdG");
    typed(&mut tui, "i[ ] ] [<Esc>");
    let items = runs(&host, &mut tui, 0, 7);
    assert_eq!(style(&items, 0), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, 2), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, 4), None);
    assert_eq!(style(&items, 6), Some(sgr::RAINBOW1));
}

#[test]
fn folded_segments_reseed_and_report_the_four_seed_budget() {
    let name = "folded_segments_reseed_and_report_the_four_seed_budget";
    if common::parent(name) {
        return;
    }
    let mut source = "fn f() {\n let first = [0];\n".to_string();
    for n in 1..=4 {
        write!(
            source,
            " // {{{{{{\n let hidden = ([0]);\n // }}}}}}\n let v{n} = [{n}];\n"
        )
        .unwrap();
    }
    source.push_str("}\n");
    let (_rig, host, mut tui) = scene(name, "one.rs", &source);
    typed(&mut tui, "3Gzc7Gzcgg");
    let two = runs(&host, &mut tui, 0, source.len());
    for n in 0..=2 {
        assert_eq!(
            style(&two, at(&source, &format!("[{n}]"))),
            Some(sgr::RAINBOW2)
        );
    }
    typed(&mut tui, "11Gzc15Gzcgg");
    let four = runs(&host, &mut tui, 0, source.len());
    for n in 0..=3 {
        assert_eq!(
            style(&four, at(&source, &format!("[{n}]"))),
            Some(sgr::RAINBOW2)
        );
    }
    assert_eq!(style(&four, at(&source, "[4]")), None);
    let ctx = host.own();
    let log = cell::resolve(&ctx, ROOT, "/sys/log").unwrap();
    let h = ctx.open(log, Rights::READ).unwrap();
    let log = ops::read(&ctx, h, 0, 65536).unwrap();
    ops::close(&ctx, h).unwrap();
    assert!(
        reovim_sdk::log::parse(&log)
            .iter()
            .any(|entry| entry.text().contains("visible-segment bound"))
    );
}

#[test]
fn pending_window_facts_do_not_block_screen_row_motion() {
    let name = "pending_window_facts_do_not_block_screen_row_motion";
    if common::parent(name) {
        return;
    }
    let source = "{\n  \"a\": [1],\n  \"b\": [2]\n}\n";
    let (_rig, host, mut tui) = scene(name, "one.json", source);
    for (keys, line) in [
        (":set wrap<CR>gj", 1),
        ("gk:set norainbowbrackets<CR>gj", 1),
        ("gk:set rainbowbrackets<CR>", 0),
    ] {
        typed(&mut tui, keys);
        runs(&host, &mut tui, 0, source.len());
        let ctx = host.own();
        let rd = cell::resolve(&ctx, ROOT, "/self/dev/windows").unwrap();
        let h = ctx.open(rd, Rights::READ).unwrap();
        let facts = windows::Call(&mut (&ctx as &dyn Calls), h)
            .facts(window(&host, 0))
            .unwrap();
        ops::close(&ctx, h).unwrap();
        assert_eq!(facts.line, line);
        assert_eq!(ops::bytes(&ctx, facts.over).unwrap(), source.as_bytes());
    }
}

#[test]
fn last_visible_block_opener_is_colored_before_its_mate_is_visible() {
    let name =
        "last_visible_block_opener_is_colored_before_its_mate_is_visible";
    if common::parent(name) {
        return;
    }
    let source = "// header\n".repeat(22) + "fn f() {\n let array = [1];\n}\n";
    let (_rig, host, mut tui) = scene(name, "one.rs", &source);
    let items = runs(&host, &mut tui, 0, source.len());
    assert_eq!(style(&items, at(&source, "{")), Some(sgr::RAINBOW1));
    assert_eq!(style(&items, at(&source, "[1]")), None);
    assert!(!frame(&mut tui).lines.iter().any(|s| s.contains("let array")));
}

#[path = "rainbow/clipped.rs"]
mod clipped;

#[test]
fn unmatched_opener_carries_into_the_next_rust_fence() {
    let name = "unmatched_opener_carries_into_the_next_rust_fence";
    if common::parent(name) {
        return;
    }
    for (first, expected) in [("[", sgr::RAINBOW2), ("[]", sgr::RAINBOW1)] {
        let source = format!(
            "```rust\n{first}\n```\n\n```rust\nfn second() {{}}\n```\n"
        );
        let (_rig, host, mut tui) = scene(name, "one.md", &source);
        let items = runs(&host, &mut tui, 0, source.len());
        let opener = at(&source, "()");
        assert_eq!(style(&items, at(&source, "[")), Some(sgr::RAINBOW1));
        assert_eq!(style(&items, opener), Some(expected));
        assert_eq!(style(&items, opener + 1), Some(expected));
    }
}
