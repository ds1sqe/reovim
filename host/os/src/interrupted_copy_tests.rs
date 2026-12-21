//! The old worker can be in cleanup even after its temporary is gone.

use super::super::{
    Install, RESIDENT, Staged, fill, stage, start_copy, start_new,
};
use super::{append, outcome, seal, sibling};
use crate::Error;
use crate::backend::{background_replace, reservations::on_wait};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;

#[path = "cleanup_tests.rs"]
mod cleanup;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    BeforeRemoval,
    AfterRemoval,
    ReadOnly,
    BeforeInstall,
}

// Use the real stage and its producer. Only the point at which the
// worker pauses differs from an ordinary named write.
fn held(name: &str, point: Hold) -> (Staged, Receiver<()>, SyncSender<()>) {
    let (sender, input) = mpsc::sync_channel(2);
    let (ready, paused) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::sync_channel(1);
    let pause_if = move |here| {
        if here {
            ready.send(()).unwrap();
            let _ = resume.recv();
        }
    };
    let writer =
        background_replace(name, RESIDENT, None, move |path, destination| {
            let result = stage(
                path,
                destination,
                3,
                Install::New,
                |_| Ok(()),
                |file| {
                    let sent = fill(file, 3, &input, None);
                    pause_if(matches!(
                        point,
                        Hold::BeforeRemoval | Hold::BeforeInstall
                    ));
                    sent
                },
            );
            if point == Hold::ReadOnly {
                assert_eq!(result, Err(Error::Denied.into()));
            }
            pause_if(matches!(point, Hold::AfterRemoval | Hold::ReadOnly));
            result
        })
        .unwrap();
    let first = Staged { sender, at: 0, length: 3, sealed: false, writer };
    (first, paused, release)
}

fn interrupted(test: &str, point: Hold) {
    let dir = std::env::temp_dir()
        .join(alloc::format!("reovim-{}-{test}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let copy = dir.join("copy");
    let name = copy.to_str().unwrap();
    if point == Hold::ReadOnly {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let (mut first, paused, release) = held(name, point);
    if point != Hold::ReadOnly {
        append(&mut first, 0, b"old");
    }
    let waiting = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if point == Hold::BeforeRemoval {
        assert_eq!(fs::read(sibling(&copy).unwrap()).unwrap(), b"old");
    } else {
        assert_eq!(sibling(&copy), None);
    }
    assert_eq!(crate::fs::replace(name, b"overlap"), Err(Error::Io));
    let mut next = start_new(name, 3, None).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next.poll(), None);
    assert!(matches!(start_new(name, 3, None), Err(Error::Io)));
    assert!(!copy.exists());
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Ok(()));
    assert_eq!(fs::read(&copy).unwrap(), b"new");
    assert_eq!(sibling(&copy), None);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_copy_waits_before_the_old_temporary_is_removed() {
    interrupted("before-removal", Hold::BeforeRemoval);
}

#[test]
fn a_new_copy_waits_after_the_old_temporary_is_removed() {
    interrupted("after-removal", Hold::AfterRemoval);
}

#[test]
fn a_writable_directory_still_waits_for_the_failed_worker() {
    interrupted("writable-again", Hold::ReadOnly);
}

#[test]
fn a_live_copy_keeps_its_name_through_install_after_close() {
    let path = super::path("live");
    fs::remove_file(&path).unwrap();
    let name = path.to_str().unwrap();
    let (mut first, paused, release) = held(name, Hold::BeforeInstall);
    assert!(matches!(start_new(name, 3, None), Err(Error::Io)));
    append(&mut first, 0, b"one");
    seal(&mut first);
    drop(first);
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(start_new(name, 3, None), Err(Error::Io)));
    release.send(()).unwrap();
    crate::fs::finish_saves();
    assert_eq!(fs::read(&path).unwrap(), b"one");
    fs::remove_file(path).unwrap();
}

#[test]
fn closing_a_failed_copy_late_leaves_the_next_writer_live() {
    let path = super::path("late-close");
    fs::remove_file(&path).unwrap();
    let name = path.to_str().unwrap();
    let mut failed = start_copy(name, 3, None).unwrap();
    assert_eq!(outcome(&mut failed), Err(Error::NotFound));
    let mut next = start_new(name, 3, None).unwrap();
    drop(failed);
    assert!(matches!(start_new(name, 3, None), Err(Error::Io)));
    append(&mut next, 0, b"new");
    seal(&mut next);
    outcome(&mut next).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    fs::remove_file(path).unwrap();
}

#[test]
fn a_whole_write_waits_for_two_interrupted_copies_in_order() {
    let path = super::path("twice");
    let name = path.to_str().unwrap();
    let (first, paused, release_first) = held(name, Hold::AfterRemoval);
    let first_wait = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    let (second, paused, release_second) = held(name, Hold::BeforeRemoval);
    let second_wait = on_wait(&second.writer.path);
    drop(second);
    first_wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let (wake, mut ready) = crate::wake::pair().unwrap();
    let mut next =
        crate::fs::start_replace(name, b"final".to_vec(), Some(wake)).unwrap();
    release_first.send(()).unwrap();
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    second_wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next.poll(), None);
    assert_eq!(fs::read(&path).unwrap(), b"before");
    release_second.send(()).unwrap();
    assert!(ready.wait(10_000).unwrap());
    assert_eq!(next.poll(), Some(Ok(())));
    assert_eq!(fs::read(&path).unwrap(), b"final");
    fs::remove_file(path).unwrap();
}

#[test]
fn a_waiting_copy_does_not_follow_a_redirected_link() {
    use std::os::unix::fs::symlink;
    let path = super::path("copy-target");
    let other = super::path("other-target");
    let alias = path.with_extension("link");
    symlink(&path, &alias).unwrap();
    let (first, paused, release) =
        held(path.to_str().unwrap(), Hold::AfterRemoval);
    let waiting = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut next = start_copy(alias.to_str().unwrap(), 3, None).unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    fs::remove_file(&alias).unwrap();
    symlink(&other, &alias).unwrap();
    release.send(()).unwrap();
    let result = outcome(&mut next);
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(fs::read(&other).unwrap(), b"before");
    assert_eq!(result, Err(Error::NotFound));
    fs::remove_file(alias).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_file(other).unwrap();
}

#[test]
fn a_new_copy_does_not_follow_a_redirected_directory() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir()
        .join(alloc::format!("reovim-{}-redirect", std::process::id()));
    fs::create_dir(&root).unwrap();
    let link = root.join("current");
    fs::create_dir(root.join("a")).unwrap();
    fs::create_dir(root.join("b")).unwrap();
    symlink("a", &link).unwrap();
    let (first, paused, release) =
        held(root.join("a/copy").to_str().unwrap(), Hold::AfterRemoval);
    let waiting = on_wait(&first.writer.path);
    drop(first);
    paused.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut next =
        start_new(link.join("copy").to_str().unwrap(), 3, None).unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    append(&mut next, 0, b"new");
    seal(&mut next);
    fs::remove_file(&link).unwrap();
    symlink("b", &link).unwrap();
    release.send(()).unwrap();
    assert_eq!(outcome(&mut next), Err(Error::NotFound));
    assert!(!root.join("a/copy").exists());
    assert!(!root.join("b/copy").exists());
    fs::remove_dir_all(root).unwrap();
}
