//! A writer in another process cannot wake the loop, so a running save
//! asks to be polled at the busy rate when the owner says so.
mod common;

use common::one;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

fn running_save(poll: bool) -> bool {
    let rig = Rig::new(if poll { "write-poll-on" } else { "write-poll-off" });
    rig.file("a", b"a\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui =
        opened(&host, one(editor.clone()), rig.clipping(), "", Some("a"), None)
            .unwrap();
    tui.frame(80, 24).unwrap();
    editor.poll_writes(poll);
    typed(&mut tui, "iX<Esc>:w<CR>");
    editor.waiting()
}

#[test]
fn a_running_save_is_polled_only_when_asked() {
    assert!(running_save(true));
    assert!(!running_save(false));
}
