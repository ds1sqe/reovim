//! The exact grammar journeys must agree for slow and queued scalar runs.
use std::fmt::Write as _;

use super::super::{Editor, Host, Tui, frame, install, subprocess, typed};
use reovim_client_api::Key;
use reovim_client_tui::Step;

#[derive(Debug, PartialEq)]
struct Outcome {
    text: String,
    cursor: (usize, usize),
    undo: String,
    redo: String,
}

fn drain(host: &Host, tui: &mut Tui, vim: &Editor) {
    let until = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < until {
        vim.poll_pairs(&host.own()).unwrap();
        let step = tui.tick().unwrap();
        frame(tui);
        if !vim.waiting() && step == Step::Same {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("pair scalar run did not finish");
}

fn journey(
    file: &str,
    source: &str,
    setup: &str,
    keys: &str,
    expected: &str,
    slow: bool,
) -> (Outcome, u128) {
    let (host, mut tui, vim) = super::setup(file, source);
    drain(&host, &mut tui, &vim);
    typed(&mut tui, setup);
    let mut maximum = 0;
    for scalar in keys.chars() {
        let start = std::time::Instant::now();
        tui.key(Key::Char(scalar)).unwrap();
        frame(&mut tui);
        let elapsed = start.elapsed().as_nanos();
        maximum = maximum.max(elapsed);
        println!("pair_scalar,{file},{slow},{scalar:?},{elapsed}");
        if slow {
            drain(&host, &mut tui, &vim);
        }
    }
    assert!(vim.text().contains(keys), "queued authored scalars are visible");
    drain(&host, &mut tui, &vim);
    let text = vim.text();
    let cursor = vim.position();
    assert!(text == expected, "{file} {keys:?} slow={slow}: final text");
    typed(&mut tui, "<Esc>u");
    drain(&host, &mut tui, &vim);
    let undo = vim.text();
    assert!(undo == source, "{file} {keys:?} slow={slow}: undo");
    typed(&mut tui, "<C-r>");
    drain(&host, &mut tui, &vim);
    let redo = vim.text();
    assert!(redo == expected, "{file} {keys:?} slow={slow}: redo");
    (Outcome { text, cursor, undo, redo }, maximum)
}

#[test]
fn native_scalar_runs_preserve_exact_pairs_cursor_and_undo() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            concat!(
                "pairs::burst::",
                "native_scalar_runs_preserve_exact_pairs_cursor_and_undo"
            ),
            &install(),
        );
        return;
    }
    for (file, source, setup, keys, expected) in [
        ("note.txt", "\n", "i", "(ab", "(ab)\n"),
        ("note.txt", "\n", "i", "[{ab", "[{ab}]\n"),
        ("note.txt", "\n", "i", "(ab)", "(ab)\n"),
        ("note.txt", "\n", "i", "(aé", "(aé)\n"),
        ("note.py", "\n", "i", "'''", "''''''\n"),
        ("note.py", "# comment\n", "A", "(ab", "# comment(ab\n"),
        ("note.rs", "fn f() {}\n", "0f{a", "(ab", "fn f() {(ab)}\n"),
        ("note.rs", "fn f() {}\n", "0f{a", "([ab", "fn f() {([ab])}\n"),
        ("note.rs", "fn f() {}\n", "0f{a", "(ab)", "fn f() {(ab)}\n"),
        ("note.rs", "// comment\n", "A", "(ab", "// comment(ab\n"),
        (
            "note.rs",
            "fn f() { let x = \"ab\"; }\n",
            "0f\"a",
            "(q",
            "fn f() { let x = \"(qab\"; }\n",
        ),
        ("note.rs", "type X = Vec\n", "A", "<", "type X = Vec<>\n"),
        ("note.rs", "some_fn\n", "A", "<", "some_fn<>\n"),
        ("note.rs", "a\n", "A", "<10", "a<10\n"),
        ("note.rs", "a\n", "A", "<item.field", "a<item.field\n"),
        ("note.rs", "a\n", "A", "<item()", "a<item()\n"),
        ("note.rs", "a\n", "A", "<\"x\"", "a<\"x\"\n"),
        ("note.rs", "type X = Vec\n", "A", "<10", "type X = Vec<10>\n"),
        ("note.html", "<p\n", "A", ">", "<p></p>\n"),
        ("note.html", "<p\n", "A", "x", "<px\n"),
        ("note.md", "```html\n\n```\n", "ji", "<p>", "```html\n<p></p>\n```\n"),
        (
            "note.md",
            "```rust\nsome_fn\n```\n",
            "jA",
            "<",
            "```rust\nsome_fn<>\n```\n",
        ),
    ] {
        let (slow, _) = journey(file, source, setup, keys, expected, true);
        let (burst, _) = journey(file, source, setup, keys, expected, false);
        assert_eq!(burst, slow, "{file} {keys:?}");
    }
}

fn large(fenced: bool, slow: bool) -> (Outcome, u128) {
    let mut source = String::from("fn main() {\n    let value = f;\n");
    let mut index = 0;
    while source.len() < 80 * 1024 {
        writeln!(source, "    let value{index} = {index};").unwrap();
        index += 1;
    }
    source.push_str("}\n");
    let source =
        if fenced { format!("```rust\n{source}\n```\n") } else { source };
    let expected = source.replacen("f;", "fx(ab);", 1);
    let file = if fenced { "note.md" } else { "note.rs" };
    let setup = if fenced { "2j$i" } else { "j$i" };
    journey(file, &source, setup, "x(ab", &expected, slow)
}

#[test]
fn native_large_scalar_runs_equal_slow_typing() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "pairs::burst::native_large_scalar_runs_equal_slow_typing",
            &install(),
        );
        return;
    }
    for fenced in [false, true] {
        let (slow, _) = large(fenced, true);
        let (burst, _) = large(fenced, false);
        assert!(burst == slow, "80KiB fenced={fenced}: exact outcome");
    }
}

#[test]
#[ignore = "release-only 80KiB plain/fenced scalar input-to-frame budget"]
fn native_pending_scalar_frame_budget() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "pairs::burst::native_pending_scalar_frame_budget",
            &install(),
        );
        return;
    }
    for fenced in [false, true] {
        let (_, maximum) = large(fenced, false);
        assert!(maximum < 16_000_000, "fenced={fenced}: {maximum}ns");
    }
}

#[test]
fn native_cold_tag_run_preserves_names() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "pairs::burst::native_cold_tag_run_preserves_names",
            &install(),
        );
        return;
    }
    let (host, mut tui, vim) = super::setup("note.md", "```html\n\n```\n");
    typed(&mut tui, "ji");
    for scalar in "<p>".chars() {
        tui.key(Key::Char(scalar)).unwrap();
    }
    assert!(vim.text().contains("<p>"), "cold input is accepted at once");
    drain(&host, &mut tui, &vim);
    assert_eq!(vim.text(), "```html\n<p></p>\n```\n");
}
