use super::{CHUNK, Install, Part, ReplaceStep, StageError, Staged};
use crate::Error;
use crate::backend::replace_tests::disk::DISK_WAIT;
use crate::backend::replace_tests::{occupied, sibling, writable};
use crate::fs::Expected;
use alloc::vec::Vec;
use std::time::Instant;

#[path = "interrupted_copy_tests.rs"]
mod interrupted;
#[path = "swap_tests.rs"]
mod swaps;

fn path(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir()
        .join(alloc::format!("reovim-staged-{}-{name}", std::process::id()));
    std::fs::write(&path, b"before").unwrap();
    path
}

fn start_staged(path: &str, length: u64) -> Result<Staged, Error> {
    let deadline = Instant::now() + DISK_WAIT;
    loop {
        match super::start_staged(path, length, Expected::Any, None) {
            Err(Error::Busy) => assert!(Instant::now() < deadline),
            result => return result,
        }
        std::thread::yield_now();
    }
}

fn outcome(job: &mut Staged) -> Result<(), Error> {
    let deadline = Instant::now() + DISK_WAIT;
    loop {
        if let Some(result) = job.poll() {
            return result.map(drop).map_err(|error| match error {
                StageError::Host(error) => error,
                StageError::OtherNames(_) => error.into(),
                other => panic!("{other:?}"),
            });
        }
        assert!(Instant::now() < deadline, "staged worker did not finish");
        std::thread::yield_now();
    }
}

fn append(job: &mut Staged, at: u64, bytes: &[u8]) {
    let deadline = Instant::now() + DISK_WAIT;
    while !job.write(at, bytes).unwrap() {
        assert!(Instant::now() < deadline, "staged queue did not drain");
        std::thread::yield_now();
    }
}

fn seal(job: &mut Staged) {
    let deadline = Instant::now() + DISK_WAIT;
    while !job.seal().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn a_file_that_just_lost_its_name_has_no_other_names() {
    use super::{admitted, replaceable};
    let path = path("nameless");
    let name = path.to_str().unwrap();
    let old = std::fs::File::open(&path).unwrap();
    let copy = path.with_extension("copy");
    let fresh = std::fs::File::create(&copy).unwrap();
    let second = path.with_extension("second");
    std::fs::hard_link(&path, &second).unwrap();
    let two = admitted(name, old.metadata(), Install::Atomic);
    assert!(matches!(two, Err(StageError::OtherNames(_))));
    std::fs::remove_file(second).unwrap();
    std::fs::remove_file(&path).unwrap();
    // What a look at the name answers while another file replaces it.
    let found = admitted(name, old.metadata(), Install::Atomic);
    let found = found.unwrap().unwrap();
    // The save must rename its copy and never write in place.
    assert!(replaceable(&fresh, &found, Install::Atomic).unwrap());
    std::fs::remove_file(copy).unwrap();
}

#[test]
fn staged_chunks_install_only_after_exact_length_and_seal() {
    let path = path("ordered");
    let mut job =
        start_staged(path.to_str().unwrap(), (8 * CHUNK) as u64).unwrap();
    assert_eq!(job.seal(), Err(Error::Io));
    assert_eq!(job.write(1, b"bad"), Err(Error::Io));
    assert_eq!(job.write(0, &alloc::vec![0; CHUNK + 1]), Err(Error::Io));
    for index in 0..8_u8 {
        append(
            &mut job,
            u64::from(index) * CHUNK as u64,
            &alloc::vec![index; CHUNK],
        );
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    seal(&mut job);
    assert_eq!(job.write((8 * CHUNK) as u64, b""), Err(Error::Io));
    assert_eq!(outcome(&mut job), Ok(()));
    let expected: alloc::vec::Vec<u8> = (0..8_u8)
        .flat_map(|index| core::iter::repeat_n(index, CHUNK))
        .collect();
    assert_eq!(std::fs::read(&path).unwrap(), expected);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn closing_before_seal_discards_but_after_seal_continues() {
    let path = path("close");
    let name = path.to_str().unwrap();
    let mut first = start_staged(name, 3).unwrap();
    append(&mut first, 0, b"bad");
    drop(first);
    let deadline = Instant::now() + DISK_WAIT;
    let mut next = loop {
        if let Ok(job) = start_staged(name, 3) {
            break job;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    append(&mut next, 0, b"new");
    seal(&mut next);
    drop(next);
    while std::fs::read(&path).unwrap() != b"new" {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn staged_writer_refuses_linked_targets_and_temporary_fallback() {
    let path = path("links");
    let alias = path.with_extension("hard");
    std::fs::hard_link(&path, &alias).unwrap();
    let mut job = start_staged(path.to_str().unwrap(), 0).unwrap();
    assert_eq!(outcome(&mut job), Err(Error::Unsupported));
    assert_eq!(std::fs::read(&alias).unwrap(), b"before");
    // A symbolic link to it is refused as the file itself is.
    let link = path.with_extension("sym");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let mut job = start_staged(link.to_str().unwrap(), 0).unwrap();
    assert_eq!(outcome(&mut job), Err(Error::Unsupported));
    std::fs::remove_file(link).unwrap();
    std::fs::remove_file(alias).unwrap();
    std::fs::remove_file(path).unwrap();

    let (path, temporary) = occupied("pinned");
    let mut job = start_staged(&path, 0).unwrap();
    assert_eq!(outcome(&mut job), Err(Error::Unsupported));
    assert_eq!(std::fs::read(&temporary).unwrap(), b"occupied");
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    writable(&path);
    std::fs::remove_dir_all(std::path::Path::new(&path).parent().unwrap())
        .unwrap();
}

#[test]
fn a_staged_save_follows_a_symbolic_link_and_keeps_it() {
    let path = path("followed");
    let link = path.with_extension("sym");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let old = std::fs::File::open(&path).unwrap();
    let mut job = start_staged(link.to_str().unwrap(), 5).unwrap();
    append(&mut job, 0, b"after");
    seal(&mut job);
    assert_eq!(outcome(&mut job), Ok(()));
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
    // Whoever still reads the old file reads its old bytes.
    assert_eq!(std::io::read_to_string(old).unwrap(), "before");
    // A link that leads elsewhere by the end is not written through.
    let other = path.with_extension("other");
    std::fs::write(&other, b"other").unwrap();
    let mut job = start_staged(link.to_str().unwrap(), 5).unwrap();
    // The worker has begun once it makes room for a third part.
    for (at, part) in [(0, b"w"), (1, b"r"), (2, b"o"), (3, b"n"), (4, b"g")] {
        append(&mut job, at, part);
    }
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    seal(&mut job);
    assert_eq!(outcome(&mut job), Err(Error::NotFound));
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
    assert_eq!(std::fs::read(&other).unwrap(), b"other");
    for file in [link, other, path] {
        std::fs::remove_file(file).unwrap();
    }
}

#[test]
fn staged_failures_before_install_preserve_bytes_and_later_failure_is_truthful()
{
    let path = path("failures");
    for step in
        [ReplaceStep::Written, ReplaceStep::Synced, ReplaceStep::Installed]
    {
        std::fs::write(&path, b"before").unwrap();
        let how = (Install::Atomic, Expected::Any);
        let result = saved(&path, b"after", how, |at| injected(at, step));
        assert_eq!(result, Err(Error::Io.into()));
        let expected: &[u8] =
            if step == ReplaceStep::Installed { b"after" } else { b"before" };
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        assert_eq!(sibling(&path), None);
    }
    std::fs::remove_file(path).unwrap();
}

fn injected(at: ReplaceStep, step: ReplaceStep) -> std::io::Result<()> {
    if at == step {
        return Err(std::io::ErrorKind::Other.into());
    }
    Ok(())
}

#[test]
fn new_file_stays_absent_until_seal_and_cannot_clobber_a_racer() {
    let path = path("exclusive");
    std::fs::remove_file(&path).unwrap();
    let mut job = super::start_new(path.to_str().unwrap(), 4, None).unwrap();
    append(&mut job, 0, b"mine");
    assert!(!path.exists());
    std::fs::write(&path, b"theirs").unwrap();
    seal(&mut job);
    assert_eq!(outcome(&mut job), Err(Error::Exists));
    assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn new_file_preserves_a_competing_creation_after_sync() {
    use std::io::Write;

    let path = path("after-sync");
    std::fs::remove_file(&path).unwrap();
    let how = (Install::New, Expected::Any);
    let result = saved(&path, b"mine", how, |step| {
        if step == ReplaceStep::Synced {
            std::fs::File::create_new(&path)?.write_all(b"theirs")?;
        }
        Ok(())
    });
    assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    assert_eq!(result, Err(Error::Exists.into()));
    assert_eq!(sibling(&path), None);
    std::fs::remove_file(path).unwrap();
}

/// Save `bytes` as one part, `observe` told of each step.
fn saved(
    path: &std::path::Path,
    bytes: &[u8],
    how: (Install, Expected),
    observe: impl FnMut(ReplaceStep) -> std::io::Result<()>,
) -> Result<crate::Stat, StageError> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(2);
    sender.send(Part::Bytes(bytes.to_vec())).unwrap();
    sender.send(Part::Seal).unwrap();
    let length = bytes.len() as u64;
    let name = path.to_str().unwrap();
    super::stage(name, path, length, how, observe, |file| {
        super::fill(file, length, &receiver, None)
    })
}

fn named(
    path: &std::path::Path,
    observe: impl FnMut(ReplaceStep) -> std::io::Result<()>,
) -> Result<crate::Stat, StageError> {
    saved(path, b"new", (Install::Copy, Expected::Any), observe)
}

#[test]
fn relative_chain_replaces_only_the_resolved_file_after_sync() {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let file = path("chain");
    let dir = file.with_extension("dir");
    fs::create_dir(&dir).unwrap();
    let first = dir.join("first");
    let second = dir.join("second");
    let relative = std::path::Path::new("..").join(file.file_name().unwrap());
    symlink("second", &first).unwrap();
    symlink(&relative, &second).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let before = fs::metadata(&file).unwrap();
    let mut synced = false;
    named(&first, |step| {
        if step == ReplaceStep::Synced {
            assert_eq!(fs::read(&file)?, b"before");
            synced = true;
        }
        Ok(())
    })
    .unwrap();
    assert!(synced);
    assert_eq!(fs::read_link(&first).unwrap().to_str(), Some("second"));
    assert_eq!(fs::read_link(second).unwrap(), relative);
    assert_eq!(fs::read(first).unwrap(), b"new");
    let after = fs::metadata(&file).unwrap();
    assert_ne!(before.ino(), after.ino());
    assert_eq!(before.mode(), after.mode());
    assert_eq!(before.uid(), after.uid());
    assert_eq!(before.gid(), after.gid());
    fs::remove_dir_all(dir).unwrap();
    fs::remove_file(file).unwrap();
}

#[test]
fn failed_shared_write_keeps_the_whole_copy() {
    use std::fs;
    let file = path("shared");
    let other = file.with_extension("other");
    fs::hard_link(&file, &other).unwrap();
    let result = named(&file, |step| injected(step, ReplaceStep::Written));
    let temp = sibling(&file).unwrap();
    let expected = temp.to_str().unwrap().into();
    assert_eq!(result, Err(StageError::PartWritten(expected)));
    assert_eq!(fs::read(&temp).unwrap(), b"new");
    assert_eq!(fs::read(&file).unwrap(), fs::read(&other).unwrap());
    fs::remove_file(temp).unwrap();
    fs::remove_file(other).unwrap();
    fs::remove_file(file).unwrap();
}

#[test]
fn copy_preserves_the_files_group_and_mode() {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    let file = path("group");
    let original = fs::metadata(&file).unwrap();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    assert!(groups.status.success());
    let group = core::str::from_utf8(&groups.stdout)
        .unwrap()
        .split_whitespace()
        .map(|id| id.parse::<u32>().unwrap())
        .find(|id| *id != original.gid());
    if let Some(gid) = group {
        chown(&file, None, Some(gid)).unwrap();
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let before = fs::metadata(&file).unwrap();
    named(&file, |_| Ok(())).unwrap();
    let after = fs::metadata(&file).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"new");
    assert_eq!(before.mode(), after.mode());
    assert_eq!(before.gid(), after.gid());
    if group.is_some() {
        assert_ne!(before.ino(), after.ino());
    }
    fs::remove_file(file).unwrap();
}

#[test]
fn shared_write_syncs_copy_and_directory_before_overwriting() {
    use crate::backend::ReplaceStep::{
        CopySynced, DirectorySynced, Synced, Written,
    };
    use std::fs;
    let file = path("shared-sync");
    let other = file.with_extension("other");
    fs::hard_link(&file, &other).unwrap();
    for failed in [CopySynced, DirectorySynced] {
        let result = named(&file, |step| injected(step, failed));
        assert_eq!(result, Err(Error::Io.into()));
        assert_eq!(fs::read(&other).unwrap(), b"before");
    }
    let mut steps = alloc::vec::Vec::new();
    named(&file, |step| {
        steps.push(step);
        if matches!(step, CopySynced | DirectorySynced) {
            assert_eq!(fs::read(&other)?, b"before");
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(steps, [CopySynced, DirectorySynced, Written, Synced]);
    assert_eq!(fs::read(&other).unwrap(), b"new");
    fs::remove_file(other).unwrap();
    fs::remove_file(file).unwrap();
}

#[test]
fn pinned_source_refuses_the_mismatch_that_a_copy_can_write_in_place() {
    use super::verified;
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    let path = path("pinned-owner");
    let old = path.metadata().unwrap();
    let sibling = path.with_extension("stage");
    let file = fs::File::create_new(&sibling).unwrap();
    let owner = old.uid();
    let group = old.gid();
    for (observed, error) in [
        ((owner ^ 1, group), StageError::Owner),
        ((owner, group ^ 1), StageError::Group),
    ] {
        assert_eq!(
            verified(&file, &old, observed, Install::Atomic),
            Err(error)
        );
        for install in [Install::Whole, Install::Copy] {
            assert_eq!(verified(&file, &old, observed, install), Ok(false));
        }
    }
    assert_eq!(fs::read(&path).unwrap(), b"before");
    fs::remove_file(sibling).unwrap();
    fs::remove_file(path).unwrap();
}

/// Change `path` as the file another program leaves there.
type Change = fn(&std::path::Path) -> std::io::Result<()>;

const CHANGES: [(&str, Change); 5] = [
    ("written", |path| std::fs::write(path, b"theirs")),
    ("replaced", |path| {
        // The size and the time are the same: only the number tells.
        let new = path.with_extension("new");
        std::fs::write(&new, b"theirs")?;
        let time = std::fs::metadata(path)?.modified()?;
        std::fs::File::options().write(true).open(&new)?.set_modified(time)?;
        std::fs::rename(new, path)
    }),
    ("shorter", |path| {
        std::fs::File::options().write(true).open(path)?.set_len(3)
    }),
    ("removed", |path| std::fs::remove_file(path)),
    ("mode", |path| {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(path, mode)
    }),
];

fn expected(path: &std::path::Path) -> Expected {
    let found = crate::fs::stat(path.to_str().unwrap());
    found.map_or(Expected::Missing, Expected::Same)
}

/// Save over `path` while `change` happens during the sync. The bytes
/// `change` left and what the save answered.
fn changed_in_sync(
    path: &std::path::Path,
    how: (Install, Expected),
    change: Change,
) -> (Option<Vec<u8>>, Result<crate::Stat, StageError>) {
    let mut left = None;
    let result = saved(path, b"mine", how, |step| {
        if step == ReplaceStep::Synced {
            change(path)?;
            left = std::fs::read(path).ok();
        }
        Ok(())
    });
    assert_eq!(sibling(path), None);
    (left, result)
}

#[test]
fn a_change_made_before_the_sync_ends_is_not_written_over() {
    let path = path("synced-change");
    for (install, (name, change)) in [Install::Atomic, Install::Whole]
        .iter()
        .flat_map(|install| CHANGES.map(|change| (*install, change)))
    {
        std::fs::write(&path, b"before").unwrap();
        let how = (install, Expected::Any);
        let (_, forced) = changed_in_sync(&path, how, change);
        assert!(forced.is_ok(), "{name}: {forced:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"mine", "{name}");
        std::fs::write(&path, b"before").unwrap();
        let how = (install, expected(&path));
        let (left, result) = changed_in_sync(&path, how, change);
        let found = std::fs::read(&path).unwrap();
        if matches!(name, "removed" | "mode") {
            assert!(result.is_ok(), "{name}: {result:?}");
            assert_eq!(found, b"mine", "{name}");
        } else {
            assert_eq!(result, Err(StageError::Changed), "{name}");
            assert_eq!(Some(found), left, "{name}");
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_file_made_before_the_sync_ends_is_not_written_over() {
    let path = path("synced-new");
    for install in [Install::Atomic, Install::Whole] {
        std::fs::remove_file(&path).unwrap();
        let how = (install, expected(&path));
        let (_, result) =
            changed_in_sync(&path, how, |path| std::fs::write(path, b"theirs"));
        assert_eq!(result, Err(StageError::Changed));
        assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_file_written_in_place_is_looked_at_before_the_first_byte() {
    // Two names: the copy is synced, then written into the file.
    let file = path("synced-shared");
    let other = file.with_extension("other");
    std::fs::hard_link(&file, &other).unwrap();
    let how = (Install::Whole, expected(&file));
    let result = saved(&file, b"mine", how, |step| {
        if step == ReplaceStep::DirectorySynced {
            std::fs::write(&other, b"theirs")?;
        }
        Ok(())
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(std::fs::read(&file).unwrap(), b"theirs");
    assert_eq!(sibling(&file), None);
    std::fs::remove_file(other).unwrap();
    std::fs::remove_file(file).unwrap();
    // No room for a copy: the bytes go straight into the file.
    let (name, _) = occupied("synced-plain");
    let file = std::path::Path::new(&name);
    let how = (Install::Whole, expected(file));
    std::fs::write(file, b"theirs").unwrap();
    let result = saved(file, b"mine", how, |_| Ok(()));
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(std::fs::read(file).unwrap(), b"theirs");
    writable(&name);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_link_that_leads_to_another_file_by_the_end_is_not_followed() {
    let path = path("synced-link");
    let (link, other) =
        (path.with_extension("sym"), path.with_extension("other"));
    std::os::unix::fs::symlink(&path, &link).unwrap();
    std::fs::write(&other, b"other").unwrap();
    let how = (Install::Atomic, expected(&link));
    let result = saved(&link, b"mine", how, |step| {
        if step == ReplaceStep::Synced {
            std::fs::remove_file(&link)?;
            std::os::unix::fs::symlink(&other, &link)?;
        }
        Ok(())
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    // The link is gone, but the file it led to was changed.
    let how = (Install::Atomic, expected(&link));
    let result = saved(&link, b"mine", how, |step| {
        if step == ReplaceStep::Synced {
            std::fs::remove_file(&link)?;
            std::fs::write(&other, b"theirs")?;
        }
        Ok(())
    });
    assert_eq!(result, Err(StageError::Changed));
    assert_eq!(std::fs::read(&other).unwrap(), b"theirs");
    std::fs::remove_file(other).unwrap();
    std::fs::remove_file(path).unwrap();
}
