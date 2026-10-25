use super::{
    Calls, Host, Rig, Tui, editor, install, native, ops, subprocess, typed,
};
use reovim_kernel_interface::{Error, Handle, Rights};
use reovim_syntax_api::view;

#[test]
fn native_decorations_follow_the_client_draft() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "decorations::native_decorations_follow_the_client_draft",
            &install(),
        );
        return;
    }
    let rig = Rig::new("decorations-client");
    rig.file("README.md", b"# Native\n");
    native(&rig);
    let (host, mut tui, _) = editor(&rig, "README.md");
    let own = host.own();
    let syntax = ops::lookup(&own, tui.over().unwrap(), "syntax").unwrap();
    let h = own.open(syntax, Rights::READ).unwrap();
    let first = answer(&host, h, "# Native\n".len() as u64);
    assert_heading(&first, "# Native\n");
    typed(&mut tui, "Anew");
    let draft = current(&host, &tui);
    assert_eq!(draft, "# Nativenew\n");
    let edited = answer(&host, h, draft.len() as u64);
    assert!(edited.generation > first.generation);
    assert_heading(&edited, &draft);
    ops::close(&own, h).unwrap();
}

fn current(host: &Host, tui: &Tui) -> String {
    String::from_utf8(ops::bytes(&host.own(), tui.over().unwrap()).unwrap())
        .unwrap()
}

fn assert_heading(answer: &view::Decorations, text: &str) {
    assert!(answer.settled);
    let heading = answer.items.iter().find(|c| c.kind == "heading").unwrap();
    assert_eq!(heading.at, 0);
    assert_eq!(heading.len, text.len() as u64);
    let marker = answer.items.iter().find(|c| c.kind == "marker").unwrap();
    assert_eq!((marker.at, marker.len), (0, "# ".len() as u64));
}

fn answer(host: &Host, h: Handle, to: u64) -> view::Decorations {
    let own = host.own();
    let mut ctx: &dyn Calls = &own;
    (0..1000)
        .find_map(|_| {
            ready(
                view::Call(&mut ctx, h)
                    .decorations(view::Range { from: 0, to }),
            )
        })
        .expect("Client decorations did not settle")
        .unwrap()
}

fn ready(
    answer: Result<view::Decorations, Error>,
) -> Option<Result<view::Decorations, Error>> {
    if answer == Err(Error::Busy)
        || answer.as_ref().is_ok_and(|value| !value.settled)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
        return None;
    }
    Some(answer)
}

#[test]
fn first_changed_frame_keeps_fence_presentation() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        subprocess(
            "decorations::first_changed_frame_keeps_fence_presentation",
            &install(),
        );
        return;
    }
    let mut source = String::from("```rust\nf\n");
    let body =
        include_str!("../../../../../kernel/abi/tests/syntax/corpus/rust.rs");
    while source.len() + body.len() < 40 * 1024 {
        source.push_str(body);
    }
    source.push_str("```\n");
    let rig = Rig::new("markdown-first-changed-frame");
    rig.file("README.md", source.as_bytes());
    let answers = std::rc::Rc::default();
    super::observed_native(&rig, &answers);
    let (host, mut tui, _) = editor(&rig, "README.md");
    let markdown = reovim_plugin_markdown::boot();
    host.load("markdown", markdown.module, markdown.drivers).unwrap();
    typed(&mut tui, "jA");
    let first = super::frame(&mut tui);
    super::settle(&mut tui, first);
    for key in ["n", "<BS>"] {
        answers.borrow_mut().clear();
        typed(&mut tui, key);
        let changed = super::frame(&mut tui);
        assert_fence_presentation(&changed);
        assert!(
            answers.borrow().iter().any(|answer| !answer.settled),
            "first changed frame must exercise retained captures"
        );
        assert_eq!(tui.tick().unwrap(), super::Step::Changed);
        let final_frame = super::settle(&mut tui, changed);
        assert_fence_presentation(&final_frame);
    }
}

fn assert_fence_presentation(frame: &super::Frame) {
    use reovim_sdk::{look, sgr};
    assert_eq!(frame.lines[0], "rust", "opening marker stays concealed");
    let background = look::over(0, sgr::look(sgr::FENCE));
    // Retained syntax may vary while parsing; the fence owns its background.
    for row in 0..=1 {
        let paint = super::style(frame, row, 0);
        assert_eq!(look::over(paint, background), paint, "fence background");
        assert_ne!(paint, 0);
    }
}
