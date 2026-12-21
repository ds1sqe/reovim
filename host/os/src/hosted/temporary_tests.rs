use super::{AtomicU64, File, Mode, NAME_BYTES, create_sibling};
use alloc::format;
use std::fs;

#[test]
fn an_occupied_number_skips_to_a_fresh_sibling() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("reovim-occupied-{pid}"));
    fs::create_dir(&root).unwrap();
    let old = root.join(format!("note.{pid}.1~"));
    fs::write(&old, b"kept").unwrap();
    let directory = File::open(&root).unwrap();
    let (_, name) = create_sibling(
        &directory,
        "note",
        Mode::RUSR | Mode::WUSR,
        &AtomicU64::new(1),
    )
    .unwrap();
    assert_eq!(name, format!("note.{pid}.2~"));
    assert!(root.join(name).is_file());
    assert_eq!(fs::read(old).unwrap(), b"kept");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_shortened_prefix_never_opens_the_destination_itself() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("reovim-same-{pid}"));
    fs::create_dir(&root).unwrap();
    let directory = File::open(&root).unwrap();
    let suffix = format!(".{pid}.1~");
    let prefix = "x".repeat(NAME_BYTES - suffix.len());
    let destination = format!("{prefix}{suffix}");
    let (_, name) = create_sibling(
        &directory,
        &destination,
        Mode::RUSR | Mode::WUSR,
        &AtomicU64::new(1),
    )
    .unwrap();
    assert!(!root.join(destination).try_exists().unwrap());
    assert_eq!(name, format!("{prefix}.{pid}.2~"));
    assert!(root.join(name).is_file());
    let clipped = &prefix[..prefix.len() - 1];
    let (_, utf8) = create_sibling(
        &directory,
        &format!("{clipped}é"),
        Mode::RUSR | Mode::WUSR,
        &AtomicU64::new(3),
    )
    .unwrap();
    assert_eq!(utf8, format!("{clipped}.{pid}.3~"));
    assert!(root.join(utf8).is_file());
    fs::remove_dir_all(root).unwrap();
}

fn folder(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir()
        .join(format!("reovim-partial-{}-{name}", std::process::id()));
    fs::create_dir(&root).unwrap();
    root
}

#[test]
fn install_refuses_a_file_put_in_place_of_the_temporary() {
    let root = folder("changed-file");
    let file = root.join("copy");
    let name = file.to_str().unwrap();
    for exclusive in [true, false] {
        if !exclusive {
            fs::write(&file, b"original").unwrap();
        }
        let temp = super::Temporary::create(name, true).unwrap();
        let other = root.join("other");
        fs::write(&other, b"outside").unwrap();
        let staged = root.join(&temp.name);
        fs::rename(other, &staged).unwrap();
        let error = temp.install(name, exclusive).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        temp.discard(&file);
        assert_eq!(fs::read(&staged).unwrap(), b"outside");
        if exclusive {
            assert!(!file.try_exists().unwrap());
        } else {
            assert_eq!(fs::read(&file).unwrap(), b"original");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn install_refuses_a_directory_replaced_after_staging() {
    let root = folder("changed-dir");
    let dir = root.join("out");
    let file = dir.join("copy");
    let name = file.to_str().unwrap();
    fs::create_dir(&dir).unwrap();
    let temp = super::Temporary::create(name, true).unwrap();
    let moved = root.join("moved");
    fs::rename(&dir, &moved).unwrap();
    fs::create_dir(&dir).unwrap();
    let error = temp.install(name, true).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let staged = moved.join(&temp.name);
    temp.discard(&file);
    assert!(!staged.try_exists().unwrap());
    assert!(!file.try_exists().unwrap());
    assert!(!moved.join("copy").try_exists().unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_replacement_link_to_the_same_file_is_not_the_temporary() {
    let root = folder("replacement-link");
    let file = root.join("copy");
    let temp = super::Temporary::create(file.to_str().unwrap(), true).unwrap();
    let staged = root.join(&temp.name);
    let moved = root.join("moved");
    fs::rename(&staged, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &staged).unwrap();
    temp.discard(&file);
    assert_eq!(fs::read_link(&staged).unwrap(), moved);
    assert!(moved.is_file());
    fs::remove_dir_all(root).unwrap();
}

fn partial(root: &std::path::Path, name: &str) -> super::Partial {
    let destination = root.join(name);
    let temp =
        super::Temporary::create(destination.to_str().unwrap(), true).unwrap();
    super::Partial { destination, temp }
}

#[test]
fn overflow_skips_a_partial_being_removed_by_a_writer() {
    let root = folder("in-use");
    let mut table = super::Pending::new();
    table.keep(partial(&root, "active"));
    for _ in 1..super::MAX_PENDING {
        table.keep(partial(&root, "other"));
    }
    let running = table.for_write(&root.join("active"));
    let second = table.copies[1].temp.name.clone();
    let displaced = table.keep(partial(&root, "later")).unwrap();
    running[0].temp.remove().unwrap();
    assert_eq!(table.dropped, core::slice::from_ref(&second));
    assert_eq!(displaced.temp.name, second);
    assert!(!root.join(&running[0].temp.name).try_exists().unwrap());
    assert!(root.join(&second).is_file());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overflow_logs_the_incoming_partial_if_all_entries_are_in_use() {
    let root = folder("all-in-use");
    let mut table = super::Pending::new();
    for _ in 0..super::MAX_PENDING {
        table.keep(partial(&root, "active"));
    }
    let running = table.for_write(&root.join("active"));
    let incoming = partial(&root, "later");
    let name = incoming.temp.name.clone();
    let displaced = table.keep(incoming).unwrap();
    assert_eq!(table.dropped, core::slice::from_ref(&name));
    assert_eq!(displaced.temp.name, name);
    for copy in running {
        copy.temp.remove().unwrap();
    }
    assert!(root.join(&name).is_file());
    fs::remove_dir_all(root).unwrap();
}
