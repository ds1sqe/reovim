//! The directory or its permissions can change after the first bytes.

use super::{Hold, append, held, on_wait, outcome, seal, start_new};
use crate::Error;
use crate::backend::replace_tests::disk::DISK_WAIT;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn directory(test: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(alloc::format!("reovim-{}-{test}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("out")).unwrap();
    root
}

fn partial(dir: &Path) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_str().unwrap().ends_with('~'))
        .expect("staged bytes")
}

fn permissions(dir: &Path, mode: u32) {
    fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
}

fn leave_partial(out: &Path) -> PathBuf {
    let file = out.join("copy");
    let (mut old, paused, release) =
        held(file.to_str().unwrap(), Hold::BeforeRemoval);
    append(&mut old, 0, b"bad");
    drop(old);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let temp = partial(out);
    permissions(out, 0o555);
    release.send(()).unwrap();
    crate::fs::finish_saves();
    permissions(out, 0o755);
    assert_eq!(fs::read(&temp).unwrap(), b"bad");
    assert!(!file.exists());
    temp
}

fn write_fresh(file: &Path) {
    let mut next = start_new(file.to_str().unwrap(), 3, None).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    assert_eq!(outcome(&mut next), Ok(()));
    assert_eq!(fs::read(file).unwrap(), b"new");
}

#[test]
fn the_next_copy_removes_a_partial_left_in_a_read_only_directory() {
    let root = directory("late-read-only");
    let out = root.join("out");
    let old = leave_partial(&out);
    write_fresh(&out.join("copy"));
    assert!(!old.try_exists().unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn moving_the_parent_before_cleanup_leaves_the_original_name_free() {
    let root = directory("early-move");
    let out = root.join("out");
    let alt = root.join("alt");
    fs::create_dir(&alt).unwrap();
    let link = root.join("which");
    symlink(&out, &link).unwrap();
    let copy = link.join("copy");
    let name = copy.to_str().unwrap();
    let (mut first, paused, release) = held(name, Hold::BeforeRemoval);
    append(&mut first, 0, b"old");
    let waiting = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let temp = partial(&out);
    let mut next = start_new(name, 3, None).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    waiting.recv_timeout(DISK_WAIT).unwrap();
    fs::remove_file(&link).unwrap();
    symlink(&alt, &link).unwrap();
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Err(Error::NotFound));
    assert!(!alt.join("copy").exists());
    assert!(!temp.try_exists().unwrap());
    write_fresh(&out.join("copy"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cleanup_through_a_moved_parent_preserves_a_sealed_sibling() {
    let root = directory("sealed-sibling");
    let out = root.join("out");
    let alt = root.join("alt");
    fs::create_dir(&alt).unwrap();
    let link = root.join("which");
    symlink(&out, &link).unwrap();
    let (mut first, paused, release) =
        held(link.join("copy").to_str().unwrap(), Hold::BeforeRemoval);
    append(&mut first, 0, b"old");
    drop(first);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let old = partial(&out);
    let (mut sibling, sealed, install) =
        held(alt.join("copy").to_str().unwrap(), Hold::BeforeInstall);
    append(&mut sibling, 0, b"alt");
    seal(&mut sibling);
    sealed.recv_timeout(DISK_WAIT).unwrap();
    let other = partial(&alt);
    let same_name = alt.join(old.file_name().unwrap());
    if other != same_name {
        fs::write(&same_name, b"unrelated").unwrap();
    }
    fs::remove_file(&link).unwrap();
    symlink(&alt, &link).unwrap();
    release.send(()).unwrap();
    let mut next =
        start_new(out.join("copy").to_str().unwrap(), 3, None).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    let result = outcome(&mut next);
    assert_eq!(fs::read(&other).unwrap(), b"alt");
    assert_eq!(fs::read(&same_name).unwrap(), b"unrelated");
    assert_eq!(result, Ok(()));
    assert!(!old.try_exists().unwrap());
    install.send(()).unwrap();
    assert_eq!(outcome(&mut sibling), Ok(()));
    assert_eq!(fs::read(alt.join("copy")).unwrap(), b"alt");
    assert_eq!(fs::read(out.join("copy")).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_replaced_partial_belongs_to_its_new_writer() {
    let root = directory("replaced-partial");
    let out = root.join("out");
    let old = leave_partial(&out);
    fs::remove_file(&old).unwrap();
    fs::write(&old, b"outside").unwrap();
    write_fresh(&out.join("copy"));
    assert_eq!(fs::read(&old).unwrap(), b"outside");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn consecutive_stages_in_one_process_have_distinct_names() {
    let root = directory("distinct-names");
    let out = root.join("out");
    let copy = out.join("copy");
    let name = copy.to_str().unwrap();
    let (mut old, paused, release) = held(name, Hold::BeforeRemoval);
    append(&mut old, 0, b"old");
    drop(old);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let first = partial(&out);
    release.send(()).unwrap();
    let (mut next, paused, release) = held(name, Hold::BeforeInstall);
    append(&mut next, 0, b"new");
    seal(&mut next);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let second = partial(&out);
    assert_ne!(first, second);
    assert_eq!(fs::read(second).unwrap(), b"new");
    assert!(!first.try_exists().unwrap());
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Ok(()));
    assert_eq!(fs::read(copy).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn adding_a_stage_number_keeps_a_long_destination_writable() {
    let root = directory("long-name");
    let suffix = alloc::format!(".{}~", std::process::id());
    let name = "x".repeat(255 - suffix.len());
    write_fresh(&root.join(name));
    fs::remove_dir_all(root).unwrap();
}

/// The time tells a file from a later one, to which ext4 gives the number
/// of a file that is gone.
#[cfg(target_os = "linux")]
fn has_handle(file: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let made = file.created().ok();
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|fd| fd.ok()?.path().metadata().ok())
        .any(|held| {
            (held.dev(), held.ino()) == (file.dev(), file.ino())
                && held.created().ok() == made
        })
}

#[cfg(target_os = "linux")]
fn released(dir: &Path, directory: &fs::Metadata, file: &fs::Metadata) -> bool {
    if crate::backend::temporary::pending_for(&dir.join("copy")) {
        return false;
    }
    // A parallel check may still be closing the last reference.
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while has_handle(directory) || has_handle(file) {
        assert!(std::time::Instant::now() < end, "partial still open");
        std::thread::yield_now();
    }
    true
}

#[cfg(target_os = "linux")]
#[test]
fn an_unrelated_save_releases_both_handles_after_outside_removal() {
    let root = directory("outside-removal");
    let dir = root.join("out");
    let old = leave_partial(&dir);
    let directory = dir.metadata().unwrap();
    let file = old.metadata().unwrap();
    assert!(has_handle(&directory) && has_handle(&file));
    fs::remove_file(&old).unwrap();
    fs::remove_dir(&dir).unwrap();
    let other = root.join("unrelated");
    crate::fs::replace(other.to_str().unwrap(), b"other").unwrap();
    assert_eq!(fs::read(other).unwrap(), b"other");
    assert!(released(&dir, &directory, &file));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
fn pending_partial(dir: &Path) -> PathBuf {
    let path = dir.join("copy");
    let temp = crate::backend::temporary::Temporary::create(
        path.to_str().unwrap(),
        true,
    )
    .unwrap();
    let old = partial(dir);
    fs::write(&old, b"old").unwrap();
    permissions(dir, 0o555);
    temp.discard(&path);
    permissions(dir, 0o755);
    old
}

#[cfg(target_os = "linux")]
#[test]
fn a_waiting_save_drops_an_unlinked_file_in_an_unreadable_directory() {
    let root = directory("unlinked");
    let dir = root.join("out");
    let file = root.join("unrelated");
    let name = file.to_str().unwrap();
    let (mut first, paused, release) = held(name, Hold::BeforeRemoval);
    append(&mut first, 0, b"old");
    let waiting = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let old = pending_partial(&dir);
    let directory = dir.metadata().unwrap();
    let removed = old.metadata().unwrap();
    assert!(has_handle(&directory) && has_handle(&removed));
    fs::remove_file(old).unwrap();
    permissions(&dir, 0);
    let mut next = start_new(name, 3, None).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    waiting.recv_timeout(DISK_WAIT).unwrap();
    let closed = released(&dir, &directory, &removed);
    permissions(&dir, 0o755);
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Ok(()));
    assert_eq!(fs::read(file).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
    assert!(closed);
}

#[cfg(target_os = "linux")]
#[test]
fn cleanup_releases_a_moved_partial_without_removing_its_replacement() {
    let root = directory("outside-move");
    let dir = root.join("out");
    let (mut other, paused, release) =
        held(root.join("unrelated").to_str().unwrap(), Hold::BeforeRemoval);
    append(&mut other, 0, b"two");
    drop(other);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let old = pending_partial(&dir);
    let directory = dir.metadata().unwrap();
    let file = old.metadata().unwrap();
    assert!(has_handle(&directory) && has_handle(&file));
    fs::rename(&old, root.join("kept")).unwrap();
    fs::write(&old, b"outside").unwrap();
    release.send(()).unwrap();
    crate::fs::finish_saves();
    assert!(released(&dir, &directory, &file));
    assert_eq!(fs::read(old).unwrap(), b"outside");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_retry_releases_the_partial_before_installing_the_new_copy() {
    let root = directory("retried");
    let dir = root.join("out");
    let old = leave_partial(&dir);
    let directory = dir.metadata().unwrap();
    let removed = old.metadata().unwrap();
    assert!(has_handle(&directory) && has_handle(&removed));
    let moved = root.join("moved");
    fs::rename(&dir, &moved).unwrap();
    fs::create_dir(&dir).unwrap();
    let file = dir.join("copy");
    let (mut next, paused, release) =
        held(file.to_str().unwrap(), Hold::BeforeInstall);
    append(&mut next, 0, b"new");
    seal(&mut next);
    paused.recv_timeout(DISK_WAIT).unwrap();
    assert!(!moved.join(old.file_name().unwrap()).try_exists().unwrap());
    assert!(released(&dir, &directory, &removed));
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Ok(()));
    assert_eq!(fs::read(file).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn removing_the_installed_sibling_releases_a_renamed_partial() {
    let root = directory("renamed-partial");
    let dir = root.join("out");
    let file = root.join("unrelated");
    let (mut next, paused, release) =
        held(file.to_str().unwrap(), Hold::BeforeInstall);
    append(&mut next, 0, b"new");
    seal(&mut next);
    paused.recv_timeout(DISK_WAIT).unwrap();
    let old = pending_partial(&dir);
    let directory = dir.metadata().unwrap();
    let moved = old.metadata().unwrap();
    assert!(has_handle(&directory) && has_handle(&moved));
    let kept = root.join("kept");
    fs::rename(old, &kept).unwrap();
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Ok(()));
    assert!(released(&dir, &directory, &moved));
    assert_eq!(fs::read(kept).unwrap(), b"old");
    assert_eq!(fs::read(file).unwrap(), b"new");
    fs::remove_dir_all(root).unwrap();
}
