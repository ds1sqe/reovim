//! `:wa` after `:cd`: every buffer's names are ready before its write
//! starts, so a write that starts in a frame asks the tree for nothing.
mod common;

use common::one;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

/// Two unsaved buffers, one hidden, `:wa` typed after an optional `:cd`;
/// the frames that carry the second write run under a frame scope, with
/// replies that name a place held when `hold`.
fn write_all(test: &str, cd: bool, hold: bool) {
    let rig = Rig::new(test);
    std::fs::create_dir_all(rig.dir().join("sub")).unwrap();
    rig.file("a", b"a\n");
    rig.file("b", b"b\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui =
        opened(&host, one(editor.clone()), rig.clipping(), "", Some("a"), None)
            .unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "iX<Esc>:set hidden<CR>:e b<CR>iY<Esc>");
    if cd {
        typed(&mut tui, ":cd sub<CR>");
    }
    typed(&mut tui, ":wa<CR>");
    let _frame = host.wire().frame_scope();
    rig.hold_paths(hold);
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < deadline {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if rig.disk("b") == b"Yb\n" && !editor.waiting() {
            break;
        }
    }
    assert_eq!(rig.disk("a"), b"Xa\n");
    assert_eq!(rig.disk("b"), b"Yb\n");
}

#[test]
fn write_all_without_a_directory_change() {
    write_all("wa-names-plain", false, false);
}

#[test]
fn write_all_after_a_directory_change() {
    write_all("wa-names-cd", true, false);
}

#[test]
fn write_all_after_a_directory_change_with_path_replies_held() {
    write_all("wa-names-cd-held", true, true);
}

#[test]
fn a_refusal_after_a_directory_change_names_the_file_from_there() {
    let rig = Rig::new("wa-names-relative");
    std::fs::create_dir_all(rig.dir().join("sub")).unwrap();
    rig.file("a", b"a\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui =
        opened(&host, one(editor.clone()), rig.clipping(), "", Some("a"), None)
            .unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "iX<Esc>:cd sub<CR>");
    rig.file("a", b"outside\n");
    typed(&mut tui, ":w<CR>");
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < deadline {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if !editor.waiting() {
            break;
        }
    }
    assert!(editor.message().contains("\"../a\" "), "{}", editor.message());
    assert_eq!(rig.disk("a"), b"outside\n");
}
