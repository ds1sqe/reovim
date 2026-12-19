//! The socket Client needs short waits only until the result arrives.

use reovim_rig::{Rig, finish_write, opened, save_state, typed};

#[test]
fn a_remote_editor_polls_until_the_write_ends() {
    let rig = Rig::new("remote-write-poll");
    rig.file("note", b"old\n");
    let host = rig.utilities();
    let editor = super::editor(None, None, None);
    editor.hold_init(false);
    let mut tui = opened(
        &host,
        super::super::table(editor.clone()),
        rig.clipping(),
        "",
        Some("note"),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "A text<Esc>:w<CR>");
    assert_eq!(save_state(&host).unwrap().phase, "running");
    assert!(editor.waiting());
    finish_write(&host, &mut tui);
    assert_eq!(save_state(&host).unwrap().phase, "done");
    assert_eq!(rig.disk("note"), b"old text\n");
    assert!(!editor.waiting());
}
