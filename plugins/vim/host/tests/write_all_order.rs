//! After `:cd`, later writes need names even for hidden buffers.
mod common;
use common::one;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, typed};

/// `files` are opened in order with one edit each; `back` is typed after
/// the last edit (to make an earlier buffer current again), then `:cd sub`
/// and `cmd`.
fn write_all(test: &str, files: &[&str], back: &str, cmd: &str, hold: bool) {
    let rig = Rig::new(test);
    std::fs::create_dir_all(rig.dir().join("sub")).unwrap();
    for f in files {
        rig.file(f, format!("{f}\n").as_bytes());
    }
    let host = rig.utilities();
    let editor = Editor::new();
    let mut tui = opened(
        &host,
        one(editor.clone()),
        rig.clipping(),
        "",
        Some(files[0]),
        None,
    )
    .unwrap();
    tui.frame(80, 24).unwrap();
    typed(&mut tui, "iX<Esc>:set hidden<CR>");
    for f in &files[1..] {
        typed(&mut tui, &format!(":e {f}<CR>iX<Esc>"));
    }
    typed(&mut tui, back);
    typed(&mut tui, ":cd sub<CR>");
    typed(&mut tui, cmd);
    let _frame = host.wire().frame_scope();
    rig.hold_paths(hold);
    let all = |rig: &Rig| {
        files.iter().all(|f| rig.disk(f) == format!("X{f}\n").as_bytes())
    };
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    while std::time::Instant::now() < deadline {
        host.poll_owned();
        host.serve();
        tui.tick().unwrap();
        tui.frame(80, 24).unwrap();
        if all(&rig) && !editor.waiting() {
            break;
        }
    }
    for f in files {
        assert_eq!(rig.disk(f), format!("X{f}\n").as_bytes(), "{f}");
    }
}

#[test]
fn first_current_hidden_second() {
    write_all("write-order-1", &["a", "b"], ":e a<CR>", ":wa<CR>", false);
}

#[test]
fn first_current_hidden_second_held() {
    write_all("write-order-2", &["a", "b"], ":e a<CR>", ":wa<CR>", true);
}

#[test]
fn first_current_hidden_second_wqa() {
    write_all("write-order-3", &["a", "b"], ":e a<CR>", ":wqa<CR>", false);
}

#[test]
fn three_middle_current() {
    write_all("write-order-4", &["a", "b", "c"], ":e b<CR>", ":wa<CR>", false);
}

#[test]
fn three_last_current() {
    write_all("write-order-5", &["a", "b", "c"], "", ":wa<CR>", false);
}
