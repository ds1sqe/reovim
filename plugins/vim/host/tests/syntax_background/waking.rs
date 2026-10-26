//! A held highlights compile must wake an otherwise idle presentation owner.
use reovim_host::{term, wake};
use reovim_kernel_interface::{Calls, Error, Rights};
use reovim_sdk::ops;
use reovim_syntax_api::view;

use super::{Duration, Instant, Rig, editor, frame, install, jobs, load};

#[test]
#[ignore = "release-only completion wake with an idle terminal"]
fn highlights_completion_wakes_settled_tokens_without_input() {
    if std::env::var_os("REOVIM_PAINT_CHILD").is_none() {
        super::super::subprocess(
            concat!(
                "background::waking::",
                "highlights_completion_wakes_settled_tokens_without_input"
            ),
            &install(),
        );
        return;
    }
    let rig = Rig::new("syntax-highlight-wake");
    rig.file("note.rs", b"fn main() {}\n");
    let (notify, waiting) = wake::pair().unwrap();
    load(&rig, Some(notify));
    // A language admits highlights first, before its injections query.
    jobs::arm();
    let (host, mut tui, _) = editor(&rig, "note.rs");
    frame(&mut tui);
    jobs::wait_held();
    let own = host.own();
    let syntax = ops::lookup(&own, tui.over().unwrap(), "syntax").unwrap();
    let h = own.open(syntax, Rights::READ).unwrap();
    let mut calls: &dyn Calls = &own;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match view::Call(&mut calls, h).node(0) {
            Ok(nodes) => {
                assert!(
                    nodes.items.iter().any(|node| node.kind == "function_item")
                );
                break;
            }
            Err(Error::Busy) => {}
            other => panic!("forest readiness: {other:?}"),
        }
        assert!(Instant::now() < deadline, "forest did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
    let range = view::Range { from: 0, to: 13 };
    let provisional = view::Call(&mut calls, h).tokens(range.clone()).unwrap();
    assert!(!provisional.settled, "forest ready, highlights still held");
    assert!(jobs::held());
    // Drain earlier completions before releasing highlights.
    loop {
        let began = Instant::now();
        assert_eq!(term::poll_woken(50, &waiting).unwrap(), None);
        if began.elapsed() >= Duration::from_millis(40) {
            break;
        }
    }
    jobs::release();
    let began = Instant::now();
    assert_eq!(term::poll_woken(5000, &waiting).unwrap(), None);
    assert!(began.elapsed() < Duration::from_secs(1), "completion must wake");
    // One wake services completion; no input or periodic retry intervenes.
    let tokens = view::Call(&mut calls, h).tokens(range).unwrap();
    assert!(tokens.settled);
    assert!(
        tokens.items.iter().any(|capture| capture.kind == "keyword.function")
    );
    tui.tick().unwrap();
    let screen = frame(&mut tui);
    super::super::colour(&screen, 0, "fn", "keyword");
    ops::close(&own, h).unwrap();
}
