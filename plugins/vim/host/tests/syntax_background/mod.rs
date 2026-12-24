#![allow(unsafe_code)]
//! Real native parser work held while authored input is presented.
mod edited;
mod jobs;
mod probes;
mod waking;

use std::time::{Duration, Instant};

use reovim_client_api::Key;
use reovim_host::{clock, native, wake};
use reovim_rig::own_time;

use super::{Editor, Host, Rig, Step, Tui, editor, frame, install, typed};

fn load(
    rig: &Rig,
    wake: Option<wake::Sender>,
) -> std::sync::Weak<native::Library> {
    let (name, booted, weak) = super::binding::load(wake, jobs::binder);
    rig.load(&name, booted).unwrap();
    weak
}

fn settled(host: &Host, tui: &mut Tui, vim: &Editor) {
    frame(tui);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        vim.poll_pairs(&host.own()).unwrap();
        let step = tui.tick().unwrap();
        frame(tui);
        if step == Step::Same && !vim.waiting() {
            return;
        }
        assert!(Instant::now() < deadline, "native syntax did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_replaced_marker_stays_visible_in_both_windows_while_parsing() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        super::subprocess(
            concat!(
                "background::",
                "a_replaced_marker_stays_visible_in_both_windows_while_parsing"
            ),
            &install(),
        );
        return;
    }
    let rig = Rig::new("held-marker");
    rig.file("note.md", b"# Title\nnext\n\n`code`\n");
    load(&rig, None);
    let (host, mut tui, vim) = editor(&rig, "note.md");
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    settled(&host, &mut tui, &vim);
    typed(&mut tui, "j<C-w>v");
    settled(&host, &mut tui, &vim);
    let before = frame(&mut tui);
    assert_eq!(
        before.lines[0].matches("Title").count(),
        2,
        "{:?}",
        before.lines
    );
    assert!(!before.lines[0].contains('#'));
    typed(&mut tui, "gg");
    frame(&mut tui);
    jobs::arm();
    typed(&mut tui, "r!j");
    let first = frame(&mut tui);
    let step = tui.tick().unwrap();
    let next = frame(&mut tui);
    jobs::wait_held();
    jobs::release();
    assert_eq!(step, Step::Changed);
    for screen in [first, next] {
        assert_eq!(screen.lines[0].matches("! Title").count(), 2);
        assert_eq!(screen.lines[3].matches("code").count(), 2);
        assert!(!screen.lines[3].contains('`'));
    }
    settled(&host, &mut tui, &vim);
    let ready = frame(&mut tui);
    assert_eq!(ready.lines[0].matches("! Title").count(), 2);
}

const FRAME: u64 = 16_000_000;

fn frame_began() -> [u64; 2] {
    [own_time(), clock::thread_cpu().unwrap()]
}

/// Other programs' time is not the frame's; a wait of its own is.
fn frame_ended(scalar: char, [own, cpu]: [u64; 2]) {
    let cpu = clock::thread_cpu().unwrap() - cpu;
    let own = own_time() - own;
    let waited = own.saturating_sub(cpu);
    println!("held_parser_scalar,{scalar:?},{own},waited={waited}");
    assert!(waited < FRAME, "input presentation waited {waited}ns");
    // A debug build works that long by itself, so only release is judged.
    assert!(cfg!(debug_assertions) || own < FRAME, "presentation: {own}ns");
}

#[test]
fn native_held_parser_presents_scalars_and_preserves_undo() {
    let name =
        "background::native_held_parser_presents_scalars_and_preserves_undo";
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        super::subprocess(name, &install());
        return;
    }
    let rig = Rig::new("syntax-held-parser");
    let mut source = String::from("```rust\nfn main() {\n    let value = f;\n");
    while source.len() < 80 * 1024 {
        source.push_str("    let value = 123;\n");
    }
    source.push_str("}\n```\n");
    rig.file("note.md", source.as_bytes());
    load(&rig, None);
    let (host, mut tui, vim) = editor(&rig, "note.md");
    let pairs = reovim_plugin_pairs::boot();
    host.load("pairs", pairs.module, pairs.drivers).unwrap();
    settled(&host, &mut tui, &vim);
    typed(&mut tui, "2j$i");
    settled(&host, &mut tui, &vim);
    jobs::arm();
    let began = frame_began();
    tui.key(Key::Char('x')).unwrap();
    frame(&mut tui);
    frame_ended('x', began);
    jobs::wait_held();
    for scalar in "(abé".chars() {
        let began = frame_began();
        tui.key(Key::Char(scalar)).unwrap();
        let screen = frame(&mut tui);
        frame_ended(scalar, began);
        assert!(jobs::held(), "real parser has not passed its gate");
        assert!(screen.lines.iter().any(|line| line.contains("fx(")));
    }
    assert!(vim.text().contains("fx(abé"));
    jobs::release();
    settled(&host, &mut tui, &vim);
    let expected = source.replacen("f;", "fx(abé);", 1);
    assert_eq!(vim.text(), expected);
    typed(&mut tui, "<Esc>u");
    settled(&host, &mut tui, &vim);
    assert_eq!(vim.text(), source);
    typed(&mut tui, "<C-r>");
    settled(&host, &mut tui, &vim);
    assert_eq!(vim.text(), expected);
}

#[test]
fn native_kernel_drop_pins_a_held_compile() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        super::subprocess(
            "background::native_kernel_drop_pins_a_held_compile",
            &install(),
        );
        return;
    }
    let rig = Rig::new("syntax-held-drop");
    rig.file("note.rs", b"fn main() {}\n");
    let weak = load(&rig, None);
    jobs::arm();
    let (host, mut tui, vim) = editor(&rig, "note.rs");
    frame(&mut tui);
    jobs::wait_held();
    drop(tui);
    drop(vim);
    drop(host);
    drop(rig);
    assert!(jobs::held(), "owner close did not wait for the held worker");
    assert!(weak.upgrade().is_some(), "native code stays pinned");
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let refused = reovim_kernel_abi::load_with_jobs(&path, None);
    assert!(matches!(refused, Err(reovim_kernel_interface::Error::Busy)));
    assert!(jobs::held(), "refused reload leaves the live job unchanged");
    assert!(weak.upgrade().is_some());
    let console = Rig::new("syntax-reload-console");
    console.file("note.txt", b"original\n");
    let host =
        std::rc::Rc::new(Host::over(console.client(), reovim_host::clock::now));
    let rvm = reovim_client::Rvm::new(Box::new(|path| {
        reovim_kernel_abi::load_with_jobs(path, None)
    }));
    reovim_client::bin::boot(&host, rvm).unwrap();
    let term = reovim_sdk::env::surface();
    host.load("term", term.module, term.drivers).unwrap();
    let fipe = reovim_plugin_fipe::boot();
    host.load("fipe", fipe.module, fipe.drivers).unwrap();
    let vim = Editor::new();
    let held = vim.clone();
    let table: reovim_client::dev::Table =
        Box::new(move |_| Some(("vim".into(), held.booted())));
    let mut tui = super::opened(
        &host,
        table,
        super::Clip::none(),
        "",
        Some("note.txt"),
        None,
    )
    .unwrap();
    let command = format!(":load -l {path}<CR>");
    typed(&mut tui, &command);
    println!("reload_while_held_message={}", vim.message());
    assert_eq!(vim.message(), "module is still in use; :load again shortly");
    assert_eq!(vim.text(), "original\n");
    assert!(
        reovim_sdk::cell::resolve(
            &host.own(),
            reovim_client::ROOT,
            "/self/syntax",
        )
        .is_err()
    );
    assert!(jobs::held());
    jobs::release();
    super::binding::released();
    assert!(weak.upgrade().is_none(), "native code pin retired");
    typed(&mut tui, &command);
    println!("reload_after_release_message={}", vim.message());
    reovim_sdk::cell::resolve(&host.own(), reovim_client::ROOT, "/self/syntax")
        .expect("same payload loads after final stop and close");
    assert_eq!(vim.text(), "original\n");
}
