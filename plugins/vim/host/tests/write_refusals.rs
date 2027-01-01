//! A write that is refused before it begins says why on the row. The name
//! of the file that was not written takes no room from that.

mod common;

use std::os::unix::fs::PermissionsExt;

use common::{completed, one};
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened, status};

/// What is typed, how the message ends, and the names beside it.
const ROWS: [(&str, &str, &str); 9] = [
    (
        ":w! nodir/../a.txt",
        "no directory before \"..\" in \"nodir/../a.txt\"",
        "",
    ),
    (":w nodir/../q/x", "no directory before \"..\" in \"nodir/../q/x\"", ""),
    (":w dir", "E17: \"dir\" is a directory", "not written: \"dir\""),
    (":w! dir", "E502: \"dir\" is a directory", "not written: \"dir\""),
    (":w ro/x", "Denied", "not written: \"ro/x\""),
    (":w ro/a-name-that-is-long-enough", "Denied", ""),
    (":w ro/new/x", "ro/new/: permission denied", ""),
    (":w taken", "File exists (add ! to override)", "not written: \"taken\""),
    (":wa", "\"file\" is a directory", "not written: \"file\""),
];

#[test]
fn the_row_says_why_before_it_names_the_file() {
    let rig = Rig::new("write-refusals");
    let dir = rig.dir().to_owned();
    for name in ["dir", "ro"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    for name in ["file", "taken"] {
        rig.file(name, b"text\n");
    }
    let allowed = |mode| std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(dir.join("ro"), allowed(0o555)).unwrap();
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let clip = rig.clipping();
    let mut tui = opened(&host, table, clip, "", Some("file"), None).unwrap();
    let notices = reovim_plugin_notifications::boot();
    host.load("notifications", notices.module, notices.drivers).unwrap();
    status(&mut tui); // Notices come after the first frame.
    completed(&host, &mut tui, "x");
    for (keys, why, names) in ROWS {
        if keys == ":wa" {
            std::fs::remove_file(dir.join("file")).unwrap();
            std::fs::create_dir(dir.join("file")).unwrap();
        }
        completed(&host, &mut tui, &format!("{keys}<CR>"));
        let (row, message) = (status(&mut tui), editor.message());
        assert!(message.ends_with(why), "{keys}: {message}");
        let whole: String = message.chars().take(80).collect();
        let beside = row.trim_end().strip_prefix(&whole);
        assert_eq!(beside.map(str::trim_start), Some(names), "{keys}: {row}");
    }
    std::fs::set_permissions(dir.join("ro"), allowed(0o755)).unwrap();
}

#[test]
fn a_line_end_in_a_name_stays_on_the_row() {
    let rig = Rig::new("write-refusals-line-end");
    let name = "nl\nx";
    rig.file(name, b"text\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let clip = rig.clipping();
    let mut tui = opened(&host, table, clip, "", Some(name), None).unwrap();
    let notices = reovim_plugin_notifications::boot();
    host.load("notifications", notices.module, notices.drivers).unwrap();
    status(&mut tui); // Notices come after the first frame.
    completed(&host, &mut tui, "x");
    std::fs::remove_file(rig.dir().join(name)).unwrap();
    std::fs::create_dir(rig.dir().join(name)).unwrap();
    completed(&host, &mut tui, ":w<CR>");
    let row = status(&mut tui);
    assert!(row.ends_with("not written: \"nl^Jx\""), "{row:?}");
    assert!(!row.contains('\n'), "{row:?}");
    assert_eq!(editor.message(), "E502: \"nl^Jx\" is a directory");
}

#[test]
fn a_directory_made_for_a_file_is_named_on_one_line() {
    let rig = Rig::new("write-refusals-directory");
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let clip = rig.clipping();
    let name = Some("d\n\x1b/new");
    let mut tui = opened(&host, table, clip, "", name, None).unwrap();
    completed(&host, &mut tui, "ix<Esc>:w<CR>");
    assert_eq!(editor.message(), "written; made directory d^J^[/");
}

/// Not as Neovim, on purpose: see `plugins/vim/addresses.md`.
#[test]
fn nothing_is_written_or_deleted_for_a_part_of_an_address() {
    let rig = Rig::new("write-refusals-address");
    rig.file("file", b"one\ntwo\nthree\n");
    rig.file("out", b"kept\n");
    let host = rig.utilities();
    let editor = Editor::new();
    let table = one(editor.clone());
    let clip = rig.clipping();
    let mut tui = opened(&host, table, clip, "", Some("file"), None).unwrap();
    for (address, part) in
        [("%5", "5"), ("%+1", "+1"), ("3.", "."), ("1,3$", "$")]
    {
        for command in ["w! out", "d", "s/o/X/", "g/o/d"] {
            let line = format!(":{address}{command}<CR>");
            completed(&host, &mut tui, &line);
            let refusal = format!("E488: Trailing characters: {part}");
            assert_eq!(editor.message(), refusal, "{line}");
        }
    }
    assert_eq!(rig.disk("out"), b"kept\n");
    assert_eq!(editor.text(), "one\ntwo\nthree\n");
}
