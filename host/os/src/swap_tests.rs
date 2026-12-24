//! Another program at each step of putting a copy in place.

use super::{CHANGES, Change, expected, path, saved, sibling};
use crate::backend::ReplaceStep::{self, Looked, Returning, Swapped, Synced};
use crate::backend::staged::Install;
use crate::backend::temporary::PLAIN;
use crate::fs::{Expected, StageError};
use alloc::vec::Vec;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

const KINDS: [Install; 2] = [Install::Atomic, Install::Whole];

/// Put a file with `bytes` over `path`, as another program saves.
fn renamed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    fs::write(&new, bytes)?;
    fs::rename(new, path)
}

/// Save over `path`, with `act` told how often each step came before.
fn save(
    path: &Path,
    install: Install,
    mut act: impl FnMut(ReplaceStep, usize) -> io::Result<()>,
) -> Result<crate::Stat, StageError> {
    let mut steps = Vec::new();
    saved(path, b"mine", (install, expected(path)), |step| {
        let before = steps.iter().filter(|old| **old == step).count();
        steps.push(step);
        act(step, before)
    })
}

fn at_the_swap(path: &Path, install: Install, (name, change): (&str, Change)) {
    fs::write(path, b"before").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut left = None;
    let result = save(path, install, |step, _| {
        if step == Looked {
            change(path)?;
            left = fs::read(path).ok();
        }
        Ok(())
    });
    let found = fs::read(path).unwrap();
    if matches!(name, "removed" | "mode") {
        assert!(result.is_ok(), "{name}: {result:?}");
        assert_eq!(found, b"mine", "{name}");
        let mode = if name == "mode" { 0o600 } else { 0o644 };
        let now = path.metadata().unwrap().mode() & 0o777;
        assert!(name == "removed" || now == mode, "{name}: {now:o}");
    } else {
        assert_eq!(result, Err(StageError::Changed), "{name}");
        assert_eq!(Some(found), left, "{name}");
    }
    assert_eq!(sibling(path), None, "{name}");
}

#[test]
fn a_change_after_the_last_look_is_given_back() {
    let path = path("swap-looked");
    for install in KINDS {
        for change in CHANGES {
            at_the_swap(&path, install, change);
        }
    }
    fs::remove_file(path).unwrap();
}

#[test]
fn a_file_made_after_the_last_look_is_not_written_over() {
    let path = path("swap-made");
    for install in KINDS {
        fs::remove_file(&path).unwrap();
        let result = save(&path, install, |step, _| match step {
            Looked => fs::write(&path, b"theirs"),
            _ => Ok(()),
        });
        assert_eq!(result, Err(StageError::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
        assert_eq!(sibling(&path), None);
    }
    fs::remove_file(path).unwrap();
}

fn in_place_of_the_file(path: &Path, make: fn(&Path) -> io::Result<()>) {
    let result = save(path, Install::Atomic, |step, _| match step {
        Looked => fs::remove_file(path).and_then(|()| make(path)),
        _ => Ok(()),
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(sibling(path), None);
}

#[test]
fn a_directory_or_a_link_in_place_of_the_file_is_given_back() {
    let made = path("swap-kind");
    in_place_of_the_file(&made, |path| fs::create_dir(path));
    fs::remove_dir(&made).unwrap();
    let made = path("swap-kind");
    in_place_of_the_file(&made, |path| {
        std::os::unix::fs::symlink("elsewhere", path)
    });
    assert_eq!(fs::read_link(&made).unwrap(), Path::new("elsewhere"));
    fs::remove_file(made).unwrap();
}

#[test]
fn a_file_put_there_after_the_swap_stays_and_the_save_is_done() {
    let path = path("swap-after");
    let result = save(&path, Install::Atomic, |step, _| match step {
        Swapped => renamed(&path, b"theirs"),
        _ => Ok(()),
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fs::read(&path).unwrap(), b"theirs");
    assert_eq!(sibling(&path), None);
    fs::remove_file(path).unwrap();
}

#[test]
fn bytes_written_through_an_open_file_at_the_swap_are_given_back() {
    use std::os::unix::fs::FileExt;
    let path = path("swap-open");
    let file = fs::File::options().write(true).open(&path).unwrap();
    let result = save(&path, Install::Atomic, |step, _| match step {
        Swapped => file.write_all_at(b"theirs", 0),
        _ => Ok(()),
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(fs::read(&path).unwrap(), b"theirs");
    assert_eq!(sibling(&path), None);
    fs::remove_file(path).unwrap();
}

/// Another program saves at the look and `again` times more, once before
/// each swap back; what it saved last.
fn saved_again(path: &Path, again: usize) -> Vec<u8> {
    let mut last = Vec::new();
    let result = save(path, Install::Atomic, |step, before| match step {
        Looked => renamed(path, b"first"),
        Returning if before < again => {
            last = alloc::format!("again {before}").into_bytes();
            renamed(path, &last)
        }
        _ => Ok(()),
    });
    assert_eq!(result, Err(StageError::Changed), "{again}");
    last
}

#[test]
fn the_newest_file_wins_while_the_names_are_swapped_back() {
    let path = path("swap-back");
    for again in 1..5 {
        fs::write(&path, b"before").unwrap();
        let last = saved_again(&path, again);
        assert_eq!(fs::read(&path).unwrap(), last, "{again}");
        assert_eq!(sibling(&path), None, "{again}");
    }
    // Removed instead: what they wrote is not lost.
    fs::write(&path, b"before").unwrap();
    let result = save(&path, Install::Atomic, |step, _| match step {
        Looked => renamed(&path, b"first"),
        Returning => fs::remove_file(&path),
        _ => Ok(()),
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(sibling(&path), None);
    fs::remove_file(path).unwrap();
}

#[test]
fn bytes_written_into_the_copy_before_it_is_taken_back_stay_beside() {
    let path = path("swap-into");
    for at in [Swapped, Returning] {
        fs::write(&path, b"before").unwrap();
        let result = save(&path, Install::Atomic, |step, _| match step {
            Looked => renamed(&path, b"first"),
            step if step == at => fs::write(&path, b"second"),
            _ => Ok(()),
        });
        assert_eq!(result, Err(StageError::Changed), "{at:?}");
        assert_eq!(fs::read(&path).unwrap(), b"first", "{at:?}");
        let copy = sibling(&path).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"second", "{at:?}");
        fs::remove_file(copy).unwrap();
    }
    fs::remove_file(path).unwrap();
}

/// The first file they saved is back under the name when they write into
/// it: neither those bytes nor the second file are lost.
#[test]
fn bytes_written_into_their_first_file_stay_beside_the_second() {
    let path = path("swap-third");
    let result =
        save(&path, Install::Atomic, |step, before| match (step, before) {
            (Looked, _) => renamed(&path, b"first"),
            (Returning, 0) => renamed(&path, b"second"),
            (Returning, 1) => fs::write(&path, b"third"),
            _ => Ok(()),
        });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(fs::read(&path).unwrap(), b"second");
    let copy = sibling(&path).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), b"third");
    fs::remove_file(copy).unwrap();
    fs::remove_file(path).unwrap();
}

/// Another program saves, and then ours ends at step `at`: the disk is as
/// a kill leaves it, but that a copy which never had the name is removed.
fn ends(path: &Path, at: ReplaceStep) -> (Vec<u8>, Option<Vec<u8>>) {
    fs::write(path, b"before").unwrap();
    let theirs = at.min(Looked);
    let result = save(path, Install::Atomic, |step, _| {
        if step == theirs {
            renamed(path, b"theirs")?;
        }
        (step != at).then_some(()).ok_or_else(|| io::ErrorKind::Other.into())
    });
    assert!(result.is_err(), "{at:?}");
    let copy = sibling(path);
    let beside = copy.as_ref().map(|copy| fs::read(copy).unwrap());
    if let Some(copy) = copy {
        fs::remove_file(copy).unwrap();
    }
    (fs::read(path).unwrap(), beside)
}

#[test]
fn a_save_that_ends_at_any_step_leaves_whole_files() {
    let path = path("swap-killed");
    for step in [Synced, Looked] {
        assert_eq!(ends(&path, step), (b"theirs".to_vec(), None), "{step:?}");
    }
    for step in [Swapped, Returning] {
        let expected = (b"mine".to_vec(), Some(b"theirs".to_vec()));
        assert_eq!(ends(&path, step), expected, "{step:?}");
    }
    fs::remove_file(path).unwrap();
}

fn mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

fn private_during(path: &Path, install: Install, any: bool) {
    fs::write(path, b"before").unwrap();
    mode(path, 0o644).unwrap();
    let over = if any { Expected::Any } else { expected(path) };
    let mut open = Vec::new();
    let result = saved(path, b"mine", (install, over), |step| {
        if step == Synced {
            mode(path, 0o600)?;
        }
        open.push((step, path.metadata()?.mode() & 0o777));
        Ok(())
    });
    assert!(result.is_ok(), "{result:?}");
    open.retain(|(step, mode)| *step >= Synced && *mode != 0o600);
    assert_eq!(open, []);
    assert_eq!(fs::read(path).unwrap(), b"mine");
}

#[test]
fn a_mode_set_during_the_sync_is_kept() {
    let path = path("swap-mode");
    for install in KINDS {
        private_during(&path, install, false);
        private_during(&path, install, true);
    }
    fs::remove_file(path).unwrap();
}

fn mode_at(path: &Path, at: ReplaceStep, theirs: bool) {
    fs::write(path, b"before").unwrap();
    mode(path, 0o644).unwrap();
    let result = save(path, Install::Atomic, |step, _| {
        if step == Looked && theirs {
            renamed(path, b"theirs")?;
        }
        if step == at { mode(path, 0o600) } else { Ok(()) }
    });
    let case = alloc::format!("{at:?} {theirs}");
    assert_eq!(result.is_err(), theirs, "{case}");
    let found = path.metadata().unwrap().mode() & 0o777;
    assert_eq!(found, 0o600, "{case}: {found:o}");
    let bytes: &[u8] = if theirs { b"theirs" } else { b"mine" };
    assert_eq!(fs::read(path).unwrap(), bytes, "{case}");
    assert_eq!(sibling(path), None, "{case}");
}

#[test]
fn a_mode_set_after_the_swap_is_kept() {
    let path = path("swap-mode-after");
    mode_at(&path, Swapped, false);
    for at in [Looked, Swapped, Returning] {
        mode_at(&path, at, true);
    }
    // One before the swap and one after it: the later one stays.
    let result = save(&path, Install::Atomic, |step, _| match step {
        Looked => mode(&path, 0o640),
        Swapped => mode(&path, 0o400),
        _ => Ok(()),
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o400);
    fs::remove_file(path).unwrap();
}

#[test]
fn a_file_system_that_cannot_swap_names_is_saved_on_as_before() {
    PLAIN.set(true);
    let path = path("swap-none");
    for install in KINDS {
        fs::write(&path, b"before").unwrap();
        let mut steps = Vec::new();
        save(&path, install, |step, _| {
            steps.push(step);
            Ok(())
        })
        .unwrap();
        assert!(!steps.contains(&Swapped));
        assert_eq!(fs::read(&path).unwrap(), b"mine");
        let result = save(&path, install, |step, _| match step {
            Synced => renamed(&path, b"theirs"),
            _ => Ok(()),
        });
        assert_eq!(result, Err(StageError::Changed));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
    }
    // A new name, free and taken.
    fs::remove_file(&path).unwrap();
    let how = (Install::New, Expected::Any);
    saved(&path, b"mine", how, |_| Ok(())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    fs::remove_file(&path).unwrap();
    let result = saved(&path, b"mine", how, |step| match step {
        Synced => fs::write(&path, b"theirs"),
        _ => Ok(()),
    });
    assert_eq!(result, Err(crate::Error::Exists.into()));
    assert_eq!(fs::read(&path).unwrap(), b"theirs");
    assert_eq!(sibling(&path), None);
    PLAIN.set(false);
    fs::remove_file(path).unwrap();
}
