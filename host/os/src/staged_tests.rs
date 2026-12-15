use super::{CHUNK, Staged};
use crate::Error;
use std::time::{Duration, Instant};

fn path(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir()
        .join(alloc::format!("reovim-staged-{}-{name}", std::process::id()));
    std::fs::write(&path, b"before").unwrap();
    path
}

fn start_staged(path: &str, length: u64) -> Result<Staged, Error> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match super::start_staged(path, length) {
            Err(Error::Io) => assert!(Instant::now() < deadline),
            result => return result,
        }
        std::thread::yield_now();
    }
}

fn outcome(job: &mut Staged) -> Result<(), Error> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(result) = job.poll() {
            return result.map(drop);
        }
        assert!(Instant::now() < deadline, "staged worker did not finish");
        std::thread::yield_now();
    }
}

fn append(job: &mut Staged, at: u64, bytes: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !job.write(at, bytes).unwrap() {
        assert!(Instant::now() < deadline, "staged queue did not drain");
        std::thread::yield_now();
    }
}

fn seal(job: &mut Staged) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !job.seal().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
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
    let deadline = Instant::now() + Duration::from_secs(5);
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
    std::fs::remove_file(alias).unwrap();
    let link = path.with_extension("sym");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let mut job = start_staged(link.to_str().unwrap(), 0).unwrap();
    assert_eq!(outcome(&mut job), Err(Error::Unsupported));
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    std::fs::remove_file(link).unwrap();
    let temporary =
        alloc::format!("{}.{}~", path.display(), std::process::id());
    std::fs::write(&temporary, b"occupied").unwrap();
    let mut job = start_staged(path.to_str().unwrap(), 0).unwrap();
    assert_eq!(outcome(&mut job), Err(Error::Unsupported));
    assert_eq!(std::fs::read(&temporary).unwrap(), b"occupied");
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    std::fs::remove_file(temporary).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn staged_failures_before_install_preserve_bytes_and_later_failure_is_truthful()
{
    use super::{Part, receive};
    use crate::backend::ReplaceStep;
    let path = path("failures");
    for step in
        [ReplaceStep::Written, ReplaceStep::Synced, ReplaceStep::Installed]
    {
        std::fs::write(&path, b"before").unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(2);
        sender.send(Part::Bytes(b"after".to_vec())).unwrap();
        sender.send(Part::Seal).unwrap();
        let result = receive(
            path.to_str().unwrap(),
            5,
            &receiver,
            super::Install::Atomic,
            |at| injected(at, step),
        );
        assert_eq!(result, Err(Error::Io));
        let expected: &[u8] =
            if step == ReplaceStep::Installed { b"after" } else { b"before" };
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        let temporary =
            alloc::format!("{}.{}~", path.display(), std::process::id());
        assert!(!std::path::Path::new(&temporary).exists());
    }
    std::fs::remove_file(path).unwrap();
}

fn injected(
    at: crate::backend::ReplaceStep,
    step: crate::backend::ReplaceStep,
) -> std::io::Result<()> {
    if at == step {
        return Err(std::io::ErrorKind::Other.into());
    }
    Ok(())
}

#[test]
fn new_file_stays_absent_until_seal_and_cannot_clobber_a_racer() {
    let path = path("exclusive");
    std::fs::remove_file(&path).unwrap();
    let mut job = super::start_new(path.to_str().unwrap(), 4).unwrap();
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
    use super::{Install, Part, receive};
    use crate::backend::ReplaceStep;
    use std::io::Write;

    let path = path("after-sync");
    std::fs::remove_file(&path).unwrap();
    let name = path.to_str().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(2);
    sender.send(Part::Bytes(b"mine".to_vec())).unwrap();
    sender.send(Part::Seal).unwrap();
    let result = receive(name, 4, &receiver, Install::New, |step| {
        if step == ReplaceStep::Synced {
            std::fs::File::create_new(&path)?.write_all(b"theirs")?;
        }
        Ok(())
    });
    assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    assert_eq!(result, Err(Error::Exists));
    let temporary = alloc::format!("{name}.{}~", std::process::id());
    assert!(!std::path::Path::new(&temporary).try_exists().unwrap());
    std::fs::remove_file(path).unwrap();
}
