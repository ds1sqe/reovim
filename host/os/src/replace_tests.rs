use super::reservations::{
    MAX_REPLACEMENT_BYTES, MAX_REPLACEMENTS, Reservations,
};
use super::{
    Error, ErrorKind, Path, ReplaceStep, Vec, background_replace, io, mpsc,
    replace, staged,
};
use crate::Stat;
use crate::fs::{Expected, StageError};
use alloc::{
    format,
    string::{String, ToString},
};

fn replace_inner(
    name: &str,
    destination: &Path,
    bytes: &[u8],
    observe: impl FnMut(ReplaceStep) -> io::Result<()>,
) -> Result<Stat, StageError> {
    staged::whole(name, destination, bytes, Expected::Any, observe)
}

fn file(name: &str) -> String {
    let path = std::env::temp_dir()
        .join(format!("reovim-replace-{}-{name}", std::process::id()));
    std::fs::write(&path, b"before").unwrap();
    path.to_str().unwrap().into()
}

pub(super) fn sibling(path: &Path) -> Option<std::path::PathBuf> {
    let prefix = format!("{}.", path.file_name().unwrap().display());
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|entry| {
            let name = entry.file_name().unwrap().to_str().unwrap();
            name.starts_with(&prefix) && name.ends_with('~')
        })
}

// One occupied name no longer blocks every stage. Prevent another
// creation while leaving the original writable for a whole save.
pub(super) fn occupied(test: &str) -> (String, String) {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir()
        .join(format!("reovim-occupied-{}-{test}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("file").display().to_string();
    let temporary = format!("{path}.{}.1~", std::process::id());
    std::fs::write(&path, b"before").unwrap();
    std::fs::write(&temporary, b"occupied").unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555))
        .unwrap();
    (path, temporary)
}

pub(super) fn writable(path: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new(path).parent().unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
        .unwrap();
}

#[path = "../../../clients/rig/src/disk.rs"]
pub mod disk;

#[test]
fn replacement_syncs_before_install_and_pre_sync_failure_keeps_old_file() {
    let path = file("order");
    let mut steps = Vec::new();
    replace_inner(&path, Path::new(&path), b"after", |step| {
        steps.push(step);
        let expected: &[u8] =
            if step == ReplaceStep::Installed { b"after" } else { b"before" };
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        steps,
        [ReplaceStep::Written, ReplaceStep::Synced, ReplaceStep::Installed]
    );
    std::fs::write(&path, b"before").unwrap();
    let result = replace_inner(&path, Path::new(&path), b"lost", |step| {
        if step == ReplaceStep::Written {
            return Err(io::Error::from(ErrorKind::Other));
        }
        panic!("a refused sync cannot reach {step:?}");
    });
    assert_eq!(result, Err(Error::Io.into()));
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    assert_eq!(sibling(Path::new(&path)), None);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn temporary_fallback_syncs_in_place_and_symlink_installs_by_rename() {
    let (path, temporary) = occupied("fallback");
    let mut steps = Vec::new();
    replace_inner(&path, Path::new(&path), b"fallback", |step| {
        steps.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(steps, [ReplaceStep::Written, ReplaceStep::Synced]);
    assert_eq!(std::fs::read(&path).unwrap(), b"fallback");
    assert_eq!(std::fs::read(&temporary).unwrap(), b"occupied");
    writable(&path);
    std::fs::remove_file(temporary).unwrap();
    let link = format!("{path}.link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    steps.clear();
    replace_inner(&link, Path::new(&path), b"linked", |step| {
        steps.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        steps,
        [ReplaceStep::Written, ReplaceStep::Synced, ReplaceStep::Installed]
    );
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read(&path).unwrap(), b"linked");
    std::fs::remove_file(link).unwrap();
    std::fs::remove_dir_all(Path::new(&path).parent().unwrap()).unwrap();
}

#[test]
fn polling_and_dropping_a_blocked_writer_never_wait_and_paths_serialize() {
    let path = file("worker");
    let (release, held) = mpsc::sync_channel(1);
    let (finished, done) = mpsc::sync_channel(1);
    let mut job = background_replace(&path, 0, None, move |name, dest| {
        held.recv().unwrap();
        let installed = replace_inner(name, dest, b"durable", |_| Ok(()))?;
        finished.send(()).unwrap();
        Ok(installed)
    })
    .unwrap();
    assert_eq!(job.poll(), None);
    assert_eq!(replace(&path, b"overlap"), Err(Error::Io));
    drop(job);
    release.send(()).unwrap();
    done.recv_timeout(disk::DISK_WAIT).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"durable");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_new_relative_path_reserves_the_current_directory() {
    let name = format!("reovim-relative-{}", std::process::id());
    let reservation = super::REPLACING.reserved(&name, 0).unwrap();
    let expected = std::fs::canonicalize(".").unwrap().join(name);
    assert_eq!(*reservation.path, expected);
}

#[test]
fn write_payload_pressure_lasts_until_the_reservation_is_released() {
    let held = file("budget-held");
    let next = file("budget-next");
    // Own the whole budget without taking it from parallel save tests.
    let table = Reservations::new();
    let reservation = table.reserved(&held, MAX_REPLACEMENT_BYTES).unwrap();
    assert!(matches!(table.reserved(&next, 1), Err(Error::Io)));
    drop(reservation);
    assert!(table.reserved(&next, 1).is_ok());
    std::fs::remove_file(held).unwrap();
    std::fs::remove_file(next).unwrap();
}

#[test]
fn an_abandoned_worker_counts_until_release_even_when_others_wait() {
    let table = Reservations::new();
    let path = file("worker-limit");
    let mut held = Vec::new();
    for _ in 0..MAX_REPLACEMENTS {
        let worker = table.worker(&path, 0).unwrap();
        table.abandon(&worker.path);
        held.push(worker);
    }
    assert!(matches!(table.worker(&path, 0), Err(Error::Io)));
    drop(held.remove(0));
    assert!(table.worker(&path, 0).is_ok());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_waiting_write_shares_the_byte_limit_with_the_abandoned_worker() {
    let table = Reservations::new();
    let path = file("waiting-bytes");
    let old = table.worker(&path, 1).unwrap();
    table.abandon(&old.path);
    assert!(matches!(
        table.worker(&path, MAX_REPLACEMENT_BYTES),
        Err(Error::Io)
    ));
    let next = table.worker(&path, MAX_REPLACEMENT_BYTES - 1).unwrap();
    assert!(matches!(table.reserved("elsewhere", 1), Err(Error::Io)));
    drop(old);
    assert!(table.reserved("elsewhere", 1).is_ok());
    drop(next);
    std::fs::remove_file(path).unwrap();
}
