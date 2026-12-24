//! The std backend over a fresh directory.

#[path = "../../../clients/rig/src/disk.rs"]
mod disk;

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use reovim_host::{Error, Kind, clock, fs};

/// A directory of its own for one test, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let name = format!("reovim-host-{}-{test}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn list_and_stat_see_kinds() {
    let dir = Dir::new("list");
    std::fs::create_dir(dir.path("sub")).unwrap();
    std::fs::write(dir.path("a.txt"), b"abc").unwrap();

    let mut entries = fs::list(&dir.path("")).unwrap();
    entries.sort_by(|x, y| x.name.cmp(&y.name));
    let names: Vec<(&str, Kind)> =
        entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
    assert_eq!(names, vec![("a.txt", Kind::File), ("sub", Kind::Dir)]);

    let stat = fs::stat(&dir.path("a.txt")).unwrap();
    assert_eq!((stat.kind, stat.len), (Kind::File, 3));
    assert_eq!(fs::stat(&dir.path("sub")).unwrap().kind, Kind::Dir);
    assert_eq!(fs::stat(&dir.path("none")), Err(Error::NotFound));
    assert_eq!(fs::list(&dir.path("a.txt")), Err(Error::Io));
}

#[test]
fn read_write_create_round_trip() {
    let dir = Dir::new("rw");
    let file = dir.path("f");
    assert_eq!(fs::create(&file), Ok(()));
    assert_eq!(fs::create(&file), Err(Error::Exists));
    assert_eq!(fs::read(&dir.path("none"), 0, 8), Err(Error::NotFound));

    assert_eq!(fs::write(&file, 0, b"hello world"), Ok(11));
    assert_eq!(fs::read(&file, 6, 3).unwrap(), b"wor");
    assert_eq!(fs::read(&file, 6, 100).unwrap(), b"world");
    assert_eq!(fs::read(&file, 11, 8).unwrap(), b"");

    // A write ends the file where its bytes end.
    assert_eq!(fs::write(&file, 6, b"you"), Ok(3));
    assert_eq!(fs::read(&file, 0, 100).unwrap(), b"hello you");
    assert_eq!(fs::stat(&file).unwrap().len, 9);

    // A write makes the file it does not find.
    assert_eq!(fs::write(&dir.path("made"), 0, b"new"), Ok(3));
    assert_eq!(fs::read(&dir.path("made"), 0, 8).unwrap(), b"new");
}

#[test]
fn mkdir_makes_one_directory_and_says_what_is_in_the_way() {
    let dir = Dir::new("mkdir");
    let made = dir.path("made");
    assert_eq!(fs::mkdir(&made), Ok(()));
    assert_eq!(fs::stat(&made).unwrap().kind, Kind::Dir);
    assert_eq!(fs::mkdir(&made), Err(Error::Exists));

    // One level at a time: a parent that is not there is not made.
    let deep = dir.path("none/deep");
    assert_eq!(fs::mkdir(&deep), Err(Error::NotFound));
    let file = dir.path("f");
    fs::create(&file).unwrap();
    assert_eq!(fs::mkdir(&file), Err(Error::Exists));
}

#[test]
fn mtime_moves_with_writes() {
    let dir = Dir::new("mtime");
    let file = dir.path("f");
    fs::create(&file).unwrap();
    fs::write(&file, 0, b"x").unwrap();
    let first = fs::stat(&file).unwrap().mtime;
    // The host stamps files with a coarse clock; give it a tick.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&file, 0, b"y").unwrap();
    let second = fs::stat(&file).unwrap().mtime;
    assert!(first < second && second <= clock::now());
}

#[test]
fn replace_makes_keeps_the_mode_and_writes_through_a_link() {
    let dir = Dir::new("replace");
    let file = dir.path("f");
    assert_eq!(fs::replace(&file, b"one"), Ok(()));
    assert_eq!(fs::read(&file, 0, 8).unwrap(), b"one");

    let mode = std::fs::Permissions::from_mode(0o640);
    std::fs::set_permissions(&file, mode).unwrap();
    assert_eq!(fs::replace(&file, b"two"), Ok(()));
    assert_eq!(fs::read(&file, 0, 8).unwrap(), b"two");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640, "the mode survives the rename");

    let link = dir.path("l");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert_eq!(fs::replace(&link, b"three"), Ok(()));
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&file, 0, 8).unwrap(), b"three");

    let names: Vec<String> =
        fs::list(&dir.path("")).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names.len(), 2, "no temporary left: {names:?}");
}

#[test]
fn replace_writes_a_hard_link_in_place() {
    let dir = Dir::new("hardlink");
    let (file, other) = (dir.path("f"), dir.path("g"));
    fs::replace(&file, b"one").unwrap();
    std::fs::hard_link(&file, &other).unwrap();
    let inode = std::fs::metadata(&file).unwrap().ino();
    assert_eq!(fs::replace(&file, b"two"), Ok(()));
    assert_eq!(fs::read(&other, 0, 8).unwrap(), b"two", "through the link");
    assert_eq!(std::fs::metadata(&file).unwrap().ino(), inode, "in place");
}

#[test]
fn read_all_reads_to_eof_and_reports_absence() {
    let dir = Dir::new("whole");
    let file = dir.path("f");
    assert_eq!(fs::read_all(&file), Err(Error::NotFound));
    std::fs::write(&file, b"first\n").unwrap();
    assert_eq!(fs::read_all(&file).unwrap(), b"first\n");
    let next = dir.path("next");
    std::fs::write(&next, b"second, longer capture\nlast line\n").unwrap();
    std::fs::rename(next, &file).unwrap();
    assert_eq!(
        fs::read_all(&file).unwrap(),
        b"second, longer capture\nlast line\n"
    );
    std::fs::write(&file, [0xff]).unwrap();
    assert_eq!(fs::read_all(&file).unwrap(), [0xff]);
    assert_eq!(fs::read_all(&dir.path("")), Err(Error::Io));
}

#[test]
fn names_include_unstatable_entries_and_refuse_instead_of_trimming() {
    let dir = Dir::new("names");
    std::fs::write(dir.path("file"), b"").unwrap();
    std::os::unix::fs::symlink("absent", dir.path("broken")).unwrap();
    let mut names = fs::names(&dir.path(""), 16, 1024).unwrap();
    names.sort();
    assert_eq!(names, ["broken", "file"]);
    assert!(matches!(
        fs::names(&dir.path(""), 1, 1024),
        Err(fs::NamesError::NoSpace)
    ));
    assert!(matches!(
        fs::names(&dir.path(""), 16, 1),
        Err(fs::NamesError::NoSpace)
    ));
}

#[test]
fn regular_metadata_omits_missing_paths_directories_and_symlinks() {
    let dir = Dir::new("regular");
    std::fs::write(dir.path("file"), b"one").unwrap();
    let stat = fs::regular(&dir.path("file")).unwrap().unwrap();
    assert_eq!(stat.kind, Kind::File);
    assert_eq!(stat.len, 3);
    assert_eq!(fs::regular(&dir.path("missing")), Ok(None));
    assert_eq!(fs::regular(dir.0.to_str().unwrap()), Ok(None));
    std::os::unix::fs::symlink(dir.path("file"), dir.path("link")).unwrap();
    assert_eq!(fs::regular(&dir.path("link")), Ok(None));
    assert_eq!(fs::metadata(&dir.path("link")), Ok(Some(stat)));
}

#[test]
fn a_renamed_source_keeps_its_bytes_and_detects_later_mutation() {
    let dir = Dir::new("source-rename");
    let path = dir.path("original");
    let moved = dir.path("moved");
    std::fs::write(&path, b"before").unwrap();
    let mut source = fs::Source::open(&path).unwrap();
    std::fs::rename(&path, &moved).unwrap();
    assert_eq!(source.read(0, 6).unwrap(), b"before");
    std::fs::write(&moved, b"changed").unwrap();
    assert_eq!(source.read(0, 6), Err(fs::SourceError::Stale));
    assert_eq!(source.read(0, 0), Err(fs::SourceError::Stale));
}

fn written_with_its_time_put_back(file: &str) {
    let before = std::fs::metadata(file).unwrap();
    std::fs::write(file, b"after!").unwrap();
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(before.modified().unwrap()).unwrap();
}

#[test]
fn a_moved_source_is_stale_once_written_with_its_time_put_back() {
    let dir = Dir::new("source-moved-written");
    let (path, moved) = (dir.path("original"), dir.path("moved"));
    std::fs::write(&path, b"before").unwrap();
    let mut source = fs::Source::open(&path).unwrap();
    std::fs::rename(&path, &moved).unwrap();
    assert_eq!(source.read(0, 6).unwrap(), b"before");
    written_with_its_time_put_back(&moved);
    assert_eq!(source.read(0, 6), Err(fs::SourceError::Stale));
}

#[test]
fn a_source_whose_file_only_lost_its_name_is_not_stale() {
    type Change = fn(&str);
    let changes: [(&str, bool, Change); 8] = [
        ("replaced", false, |f| {
            let next = format!("{f}.next");
            std::fs::write(&next, b"after!").unwrap();
            std::fs::rename(next, f).unwrap();
        }),
        ("removed", false, |f| std::fs::remove_file(f).unwrap()),
        ("mode", true, |f| {
            let mode = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(f, mode).unwrap();
        }),
        ("link added", true, |f| {
            std::fs::hard_link(f, format!("{f}.new")).unwrap();
        }),
        ("link removed", true, |f| {
            std::fs::remove_file(format!("{f}.link")).unwrap();
        }),
        ("written", true, |f| std::fs::write(f, b"after!").unwrap()),
        ("written, then replaced", true, |f| {
            std::fs::write(f, b"after").unwrap();
            std::fs::rename(f, format!("{f}.old")).unwrap();
            std::fs::write(f, b"before").unwrap();
        }),
        ("written, time put back", true, written_with_its_time_put_back),
    ];
    for (name, stale, change) in changes {
        let dir = Dir::new("source-changes");
        let path = dir.path("file");
        std::fs::write(&path, b"before").unwrap();
        std::fs::hard_link(&path, dir.path("file.link")).unwrap();
        let mut source = fs::Source::open(&path).unwrap();
        change(&path);
        let expected = if stale {
            Err(fs::SourceError::Stale)
        } else {
            Ok(b"before".to_vec())
        };
        assert_eq!(source.read(0, 6), expected, "{name}");
        assert_eq!(source.read(0, 6), expected, "{name}, read again");
        if stale {
            std::fs::remove_file(&path).unwrap();
            assert_eq!(source.read(0, 6), expected, "{name}, then removed");
        }
    }
}

const LEN: usize = 8_192;

/// Replace `file` without a pause until `done`. `aside` first renames each
/// old file to a name it keeps, as a backup does.
fn replace_until(done: &AtomicBool, file: &str, aside: bool) {
    let next = format!("{file}.next");
    let mut saves = 0_usize;
    while !done.load(Ordering::Relaxed) {
        saves += 1;
        std::fs::write(&next, [saves.to_le_bytes()[0]; LEN]).unwrap();
        if aside {
            std::fs::rename(file, format!("{file}.{saves}")).unwrap();
        }
        std::fs::rename(&next, file).unwrap();
    }
}

/// Every read of one source gives the bytes of one file.
fn read_twenty_times(mut source: fs::Source) {
    let first = source.read(0, LEN).unwrap();
    assert_eq!(first, [first[0]; LEN], "one file's bytes");
    for _ in 1..20 {
        assert_eq!(source.read(0, LEN).as_ref(), Ok(&first));
    }
}

/// Read `opened` `count` times while `file` is replaced, twenty a source.
fn read_beside_replacements(
    file: &str,
    opened: &str,
    count: usize,
    aside: bool,
) {
    /// Stops the writer also when a check fails.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    std::fs::write(file, [0; LEN]).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| replace_until(&done, file, aside));
        let _stop = Stop(&done);
        // Between the two renames of `aside` the name leads nowhere.
        let absent = Some(fs::SourceError::Host(Error::NotFound));
        std::iter::repeat_with(|| fs::Source::open(opened))
            .filter(|source| !aside || source.as_ref().err() != absent.as_ref())
            .take(count / 20)
            .for_each(|source| read_twenty_times(source.unwrap()));
    });
}

#[test]
fn a_source_read_while_its_file_is_replaced_never_goes_stale() {
    let dir = Dir::new("source-replaced");
    let file = dir.path("file");
    read_beside_replacements(&file, &file, 100_000, false);
}

#[test]
fn a_source_read_while_its_file_is_moved_aside_never_goes_stale() {
    let dir = Dir::new("source-aside");
    let file = dir.path("file");
    read_beside_replacements(&file, &file, 10_000, true);
}

#[test]
fn a_source_opened_through_a_link_is_read_while_its_file_is_replaced() {
    let dir = Dir::new("source-linked");
    std::fs::create_dir(dir.path("files")).unwrap();
    let (file, link) = (dir.path("files/file"), dir.path("link"));
    std::os::unix::fs::symlink(&file, &link).unwrap();
    read_beside_replacements(&file, &link, 100_000, false);
}

#[cfg(target_os = "linux")]
#[test]
fn opening_a_fifo_refuses_without_waiting_for_a_writer() {
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = Dir::new("source-fifo");
    let fifo = dir.path("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let (sent, received) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        sent.send(fs::Source::open(&fifo).map(drop)).unwrap();
    });
    let result = received
        .recv_timeout(Duration::from_secs(2))
        .expect("Source::open blocked on a FIFO with no writer");
    assert_eq!(result, Err(fs::SourceError::Host(Error::Unsupported)));
    worker.join().unwrap();
}

#[test]
fn metadata_omits_fifos_sockets_and_looping_links() {
    let dir = Dir::new("special-metadata");
    let fifo = dir.path("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let socket = dir.path("socket");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert_eq!(fs::metadata(&fifo), Ok(None));
    assert_eq!(fs::metadata(&socket), Ok(None));
    let link = dir.path("loop");
    std::os::unix::fs::symlink("loop", &link).unwrap();
    assert_eq!(fs::metadata(&link), Ok(None));
}

#[test]
fn a_completed_write_reports_its_own_file_after_path_replacement() {
    use std::time::Instant;

    let dir = std::env::temp_dir()
        .join(format!("reovim-written-version-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("file");
    let path = file.to_str().unwrap();
    std::fs::write(path, b"before").unwrap();
    let mut writer =
        fs::start_replace(path, b"saved".to_vec(), fs::Expected::Any, None)
            .unwrap();
    let deadline = Instant::now() + disk::DISK_WAIT;
    while std::fs::read(path).unwrap() != b"saved" {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let saved = fs::stat(path).unwrap();
    let outside = dir.join("next");
    std::fs::write(&outside, b"outside").unwrap();
    std::fs::rename(outside, path).unwrap();
    let installed = loop {
        if let Some(result) = writer.poll_written() {
            break result.unwrap();
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    assert_eq!(installed, saved);
    assert_ne!(installed, fs::stat(path).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

/// The caller holds the bytes already, so refusing them saves nothing.
#[test]
fn large_replacements_of_other_files_all_start() {
    let dir = Dir::new("large");
    let paths: Vec<_> = (0..3).map(|n| dir.path(&format!("f{n}"))).collect();
    let texts: Vec<_> = (0..3u8).map(|n| vec![b'a' + n; 30 << 20]).collect();
    let mut jobs: Vec<_> = paths
        .iter()
        .zip(texts.clone())
        .map(|(path, text)| {
            fs::start_replace(path, text, fs::Expected::Any, None)
        })
        .collect::<Result<_, _>>()
        .unwrap();
    let deadline = std::time::Instant::now() + disk::DISK_WAIT;
    for (job, (path, text)) in jobs.iter_mut().zip(paths.iter().zip(texts)) {
        let mut result = job.poll_written();
        while result.is_none() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
            result = job.poll_written();
        }
        result.unwrap().unwrap();
        assert!(std::fs::read(path).unwrap() == text, "{path}");
    }
}

#[test]
fn exit_finishes_a_sealed_copy_and_discards_an_open_one() {
    let dir = Dir::new("exit");
    let saved = dir.path("saved");
    let other = dir.path("other");
    let open = dir.path("open");
    std::fs::write(&saved, b"before").unwrap();
    std::fs::hard_link(&saved, &other).unwrap();
    std::fs::write(&open, b"old").unwrap();
    let mut first = fs::start_copy(&open, 3, None).unwrap();
    assert!(first.write(0, b"bad").unwrap());
    let mut last = fs::start_copy(&saved, 3, None).unwrap();
    assert!(last.write(0, b"new").unwrap());
    assert!(last.seal().unwrap());
    drop(first);
    drop(last);
    fs::finish_saves();
    assert_eq!(std::fs::read(&other).unwrap(), b"new");
    assert_eq!(std::fs::read(&saved).unwrap(), b"new");
    assert_eq!(std::fs::read(&open).unwrap(), b"old");
    for entry in std::fs::read_dir(&dir.0).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_str().unwrap().ends_with('~'), "{name:?}");
    }
}

#[test]
fn a_staged_write_wakes_its_owner_for_each_part_and_at_the_end() {
    const CHUNK: usize = 65_536;
    const PARTS: usize = 6;
    let dir = Dir::new("woken");
    let path = dir.path("paged");
    let (sender, mut ready) = reovim_host::wake::pair().unwrap();
    let mut job = fs::start_staged(
        &path,
        (PARTS * CHUNK) as u64,
        fs::Expected::Any,
        Some(sender),
    )
    .unwrap();
    let bytes = vec![b'x'; CHUNK];
    let mut wakes = 0;
    for part in 0..PARTS {
        while !job.write((part * CHUNK) as u64, &bytes).unwrap() {
            assert!(
                ready.wait(disk::DISK_WAIT_MS).unwrap(),
                "the writer never woke us"
            );
            wakes += 1;
        }
        // The writer takes this part and says so; nothing times it.
        assert!(
            ready.wait(disk::DISK_WAIT_MS).unwrap(),
            "part {part} woke nobody"
        );
        wakes += 1;
    }
    while !job.seal().unwrap() {
        assert!(
            ready.wait(disk::DISK_WAIT_MS).unwrap(),
            "the seal woke nobody"
        );
        wakes += 1;
    }
    let done = loop {
        if let Some(result) = job.poll_written() {
            break result;
        }
        assert!(ready.wait(disk::DISK_WAIT_MS).unwrap(), "the end woke nobody");
        wakes += 1;
    };
    done.unwrap();
    assert!(wakes >= PARTS, "{wakes} wakes for {PARTS} parts");
    assert_eq!(std::fs::read(&path).unwrap().len(), PARTS * CHUNK);
}
