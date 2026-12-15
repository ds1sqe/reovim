//! Named writes where only one end of a link has room for a copy.
mod common;

use common::completed;
use reovim_client::dev::Clip;
use reovim_plugin_vim_host::Editor;
use reovim_rig::{Rig, opened};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn only_the_directory_of_the_resolved_file_needs_to_be_writable() {
    let rig = Rig::new("resolved-directory");
    rig.file("t", b"text\n");
    rig.file("target", b"old");
    let dir = rig.dir().join("locked");
    fs::create_dir(&dir).unwrap();
    symlink("../target", dir.join("link")).unwrap();
    fs::write(dir.join("one"), b"first").unwrap();
    symlink("locked/one", rig.dir().join("alias")).unwrap();
    fs::write(dir.join("two"), b"second").unwrap();
    fs::hard_link(dir.join("two"), rig.dir().join("other")).unwrap();
    let host = rig.utilities();
    let vim = Editor::new();
    let mut tui = opened(
        &host,
        common::one(vim.clone()),
        Clip::none(),
        "",
        Some("t"),
        None,
    )
    .unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    completed(&host, &mut tui, "ix<Esc>:w! locked/link<CR>");
    assert_eq!(vim.message(), "written");
    assert_eq!(rig.disk("target"), b"xtext\n");
    assert!(dir.join("link").is_symlink());
    let expected = format!(
        "E212: Can't open file for writing: \
         Cannot create a temporary file in {}",
        dir.display()
    );
    for name in ["alias", "locked/two"] {
        completed(&host, &mut tui, &format!(":w! {name}<CR>"));
        assert_eq!(vim.message(), expected);
        completed(&host, &mut tui, ":q<CR>");
        assert!(vim.message().starts_with("E37:"));
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(rig.disk("alias"), b"first");
    assert_eq!(rig.disk("other"), b"second");
    assert_eq!(rig.disk("locked/two"), b"second");
}

#[test]
fn ordinary_write_preserves_owner_group_and_mode() {
    check_writes(":w");
}

#[test]
fn forced_write_preserves_owner_group_and_mode() {
    check_writes(":w!");
}

#[test]
fn named_write_preserves_owner_group_and_mode() {
    check_writes(":w! entry");
}

fn check_writes(command: &str) {
    for mode in [0o640, 0o2750, 0o7750] {
        for kind in ["plain", "hard", "symbolic"] {
            write_entry(command, kind, mode);
        }
    }
}

fn write_entry(command: &str, kind: &str, mode: u32) {
    use std::os::unix::fs::{MetadataExt, chown};
    let rig = Rig::new(&format!("write-mode-{}-{kind}-{mode}", command.len()));
    rig.file("entry", b"old\n");
    rig.file("source", b"old\n");
    let entry = rig.dir().join("entry");
    let other = rig.dir().join("other");
    if kind == "hard" {
        fs::hard_link(&entry, &other).unwrap();
    } else if kind == "symbolic" {
        fs::rename(&entry, &other).unwrap();
        symlink("other", &entry).unwrap();
    }
    let primary = entry.metadata().unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    assert!(groups.status.success());
    if let Some(group) = core::str::from_utf8(&groups.stdout)
        .unwrap()
        .split_whitespace()
        .map(|id| id.parse::<u32>().unwrap())
        .find(|id| *id != primary)
    {
        chown(&entry, None, Some(group)).unwrap();
    }
    fs::set_permissions(&entry, fs::Permissions::from_mode(mode)).unwrap();
    let before = entry.metadata().unwrap();
    assert_eq!(before.mode() & 0o7777, mode);
    let host = rig.utilities();
    let vim = Editor::new();
    let loaded = if command.contains(' ') { "source" } else { "entry" };
    let mut tui = opened(
        &host,
        common::one(vim.clone()),
        Clip::none(),
        "",
        Some(loaded),
        None,
    )
    .unwrap();
    completed(&host, &mut tui, &format!("ix<Esc>{command}<CR>"));
    assert_eq!(vim.message(), "written", "{kind} {mode:o}");
    assert_eq!(rig.disk("entry"), b"xold\n");
    assert_eq!(entry.is_symlink(), kind == "symbolic");
    if kind != "plain" {
        assert_eq!(rig.disk("other"), b"xold\n");
    }
    let after = entry.metadata().unwrap();
    assert_eq!(after.uid(), before.uid(), "{kind}");
    assert_eq!(after.gid(), before.gid(), "{kind}");
    assert_eq!(after.mode(), before.mode(), "{kind} {mode:o}");
}
