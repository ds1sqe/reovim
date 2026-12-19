use super::{
    Duration, Error, ErrorKind, Path, ReplaceStep, Vec, background_replace, io,
    mpsc, replace, replace_inner,
};
use alloc::{format, string::String};

fn file(name: &str) -> String {
    let path = std::env::temp_dir()
        .join(format!("reovim-replace-{}-{name}", std::process::id()));
    std::fs::write(&path, b"before").unwrap();
    path.to_str().unwrap().into()
}

#[test]
fn replacement_syncs_before_install_and_pre_sync_failure_keeps_old_file() {
    let path = file("order");
    let mut steps = Vec::new();
    replace_inner(&path, b"after", |step| {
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
    let result = replace_inner(&path, b"lost", |step| {
        if step == ReplaceStep::Written {
            return Err(io::Error::from(ErrorKind::Other));
        }
        panic!("a refused sync cannot reach {step:?}");
    });
    assert_eq!(result, Err(Error::Io.into()));
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    assert!(!Path::new(&format!("{path}.{}~", std::process::id())).exists());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn temporary_fallback_syncs_in_place_and_symlink_installs_by_rename() {
    let path = file("fallback");
    let temporary = format!("{path}.{}~", std::process::id());
    std::fs::write(&temporary, b"occupied").unwrap();
    let mut steps = Vec::new();
    replace_inner(&path, b"fallback", |step| {
        steps.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(steps, [ReplaceStep::Written, ReplaceStep::Synced]);
    assert_eq!(std::fs::read(&path).unwrap(), b"fallback");
    std::fs::remove_file(temporary).unwrap();
    let link = format!("{path}.link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    steps.clear();
    replace_inner(&link, b"linked", |step| {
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
    std::fs::remove_file(path).unwrap();
}

#[test]
fn polling_and_dropping_a_blocked_writer_never_wait_and_paths_serialize() {
    let path = file("worker");
    let (release, held) = mpsc::sync_channel(1);
    let (finished, done) = mpsc::sync_channel(1);
    let owned = path.clone();
    let mut job = background_replace(&path, 0, None, move || {
        held.recv().unwrap();
        let installed = replace_inner(&owned, b"durable", |_| Ok(()))?;
        finished.send(()).unwrap();
        Ok(installed)
    })
    .unwrap();
    assert_eq!(job.poll(), None);
    assert_eq!(replace(&path, b"overlap"), Err(Error::Io));
    drop(job);
    release.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"durable");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_new_relative_path_reserves_the_current_directory() {
    let name = format!("reovim-relative-{}", std::process::id());
    let reservation = super::reserved(&name, 0).unwrap();
    assert_eq!(reservation.0, std::fs::canonicalize(".").unwrap().join(name));
}

#[test]
fn write_payload_pressure_lasts_until_the_reservation_is_released() {
    let held = file("budget-held");
    let next = file("budget-next");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reservation = loop {
        if let Ok(held) = super::reserved(&held, super::MAX_REPLACEMENT_BYTES) {
            break held;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert!(matches!(super::reserved(&next, 1), Err(Error::Io)));
    drop(reservation);
    assert!(super::reserved(&next, 1).is_ok());
    std::fs::remove_file(held).unwrap();
    std::fs::remove_file(next).unwrap();
}
