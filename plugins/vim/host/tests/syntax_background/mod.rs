#![allow(unsafe_code)]
//! Real native parser work held while authored input is presented.
mod jobs;
mod probes;
mod waking;

use std::sync::Arc;
use std::time::{Duration, Instant};

use reovim_client_api::Key;
use reovim_host::{native, wake};
use reovim_kernel_abi::{RvModule, boot_with_jobs};

use super::{Editor, Host, Rig, Step, Tui, editor, frame, install, typed};

fn load(
    rig: &Rig,
    wake: Option<wake::Sender>,
) -> std::sync::Weak<native::Library> {
    let path = std::env::var("REOVIM_SYNTAX_MODULE").unwrap();
    let library = Arc::new(native::load(&path).unwrap());
    let weak = Arc::downgrade(&library);
    let entry = native::entry(&library).unwrap();
    let bind = native::symbol(&library, c"rv_module_bind_jobs").unwrap();
    // SAFETY: this test built both native exports from the in-tree payload.
    let entry: unsafe extern "C" fn() -> *const RvModule =
        unsafe { std::mem::transmute(entry) };
    let bind: reovim_kernel_abi::work::BindJobs =
        unsafe { std::mem::transmute(bind) };
    let bind = jobs::binder(bind);
    let (name, booted) =
        unsafe { boot_with_jobs(entry(), library, bind, wake) }.unwrap();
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
    let began = Instant::now();
    tui.key(Key::Char('x')).unwrap();
    frame(&mut tui);
    let elapsed = began.elapsed().as_nanos();
    println!("held_parser_scalar,'x',{elapsed}");
    assert!(elapsed < 16_000_000, "input presentation: {elapsed}ns");
    jobs::wait_held();
    for scalar in "(abé".chars() {
        let began = Instant::now();
        tui.key(Key::Char(scalar)).unwrap();
        let screen = frame(&mut tui);
        let elapsed = began.elapsed().as_nanos();
        println!("held_parser_scalar,{scalar:?},{elapsed}");
        assert!(jobs::held(), "real parser has not passed its gate");
        assert!(elapsed < 16_000_000, "input presentation: {elapsed}ns");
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
    jobs::release();
    let deadline = Instant::now() + Duration::from_secs(5);
    while weak.upgrade().is_some() {
        assert!(Instant::now() < deadline, "native code pin did not retire");
        std::thread::yield_now();
    }
}
