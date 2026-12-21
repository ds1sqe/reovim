//! The std backend over a fresh directory.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;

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
fn metadata_omits_fifo_and_socket_entries() {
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
}

#[test]
fn a_completed_write_reports_its_own_file_after_path_replacement() {
    use std::time::{Duration, Instant};

    let dir = std::env::temp_dir()
        .join(format!("reovim-written-version-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("file");
    let path = file.to_str().unwrap();
    std::fs::write(path, b"before").unwrap();
    let mut writer = fs::start_replace(path, b"saved".to_vec(), None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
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
    let mut job =
        fs::start_staged(&path, (PARTS * CHUNK) as u64, Some(sender)).unwrap();
    let bytes = vec![b'x'; CHUNK];
    let mut wakes = 0;
    for part in 0..PARTS {
        while !job.write((part * CHUNK) as u64, &bytes).unwrap() {
            assert!(ready.wait(10_000).unwrap(), "the writer never woke us");
            wakes += 1;
        }
        // The writer takes this part and says so; nothing times it.
        assert!(ready.wait(10_000).unwrap(), "part {part} woke nobody");
        wakes += 1;
    }
    while !job.seal().unwrap() {
        assert!(ready.wait(10_000).unwrap(), "the seal woke nobody");
        wakes += 1;
    }
    let done = loop {
        if let Some(result) = job.poll_written() {
            break result;
        }
        assert!(ready.wait(10_000).unwrap(), "the end woke nobody");
        wakes += 1;
    };
    done.unwrap();
    assert!(wakes >= PARTS, "{wakes} wakes for {PARTS} parts");
    assert_eq!(std::fs::read(&path).unwrap().len(), PARTS * CHUNK);
}
