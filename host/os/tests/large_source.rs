//! What happens to a large file that is read while other programs use it.

use std::fs::{File, FileTimes, Permissions};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use reovim_host::fs::{Source, SourceError};

/// Little over the size from which a file is watched. It has no blocks.
const LEN: u64 = (64 << 20) + 4096;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let name = format!("reovim-large-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// A large file `f` with a second name `f.link`, opened.
    fn source(&self) -> (String, Source) {
        let path = self.0.join("f").to_str().unwrap().to_string();
        let file = File::create(&path).unwrap();
        file.set_len(LEN).unwrap();
        file.write_all_at(b"before", 0).unwrap();
        drop(file);
        std::fs::hard_link(&path, format!("{path}.link")).unwrap();
        let source = Source::open(&path).unwrap();
        (path, source)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(program: &str, args: &[&str]) {
    let done = Command::new(program).args(args).status().unwrap();
    assert!(done.success(), "{program} {args:?}");
}

fn mode(file: &str, mode: u32) {
    std::fs::set_permissions(file, Permissions::from_mode(mode)).unwrap();
}

fn written(file: &str) {
    let file = File::options().write(true).open(file).unwrap();
    file.write_all_at(b"after!", 0).unwrap();
}

fn written_with_its_times_put_back(file: &str) {
    let before = std::fs::metadata(file).unwrap();
    written(file);
    let times = FileTimes::new()
        .set_accessed(before.accessed().unwrap())
        .set_modified(before.modified().unwrap());
    File::open(file).unwrap().set_times(times).unwrap();
}

/// Write through a mapping, which stays for as long as the test runs.
#[allow(unsafe_code)]
fn mapped(file: &str, then: impl Fn(&File)) {
    use std::os::fd::AsRawFd as _;
    unsafe extern "C" {
        fn mmap(
            at: *mut u8,
            len: usize,
            access: i32,
            kind: i32,
            fd: i32,
            from: i64,
        ) -> *mut u8;
    }
    const READ_AND_WRITE: i32 = 3;
    const SHARED: i32 = 1;
    let file = File::options().read(true).write(true).open(file).unwrap();
    let (at, fd) = (std::ptr::null_mut(), file.as_raw_fd());
    // SAFETY: a new mapping of the first page of a file that has it; the
    // six bytes written lie in that page, which is never unmapped.
    unsafe {
        let page = mmap(at, 4096, READ_AND_WRITE, SHARED, fd, 0);
        assert_ne!(page.addr(), usize::MAX, "no mapping");
        page.copy_from(b"after!".as_ptr(), 6);
    }
    then(&file);
}

type Change = fn(&str);

const KEPT: [(&str, Change); 9] = [
    ("mode", |f| mode(f, 0o600)),
    ("same mode", |f| mode(f, 0o644)),
    ("owner", |f| {
        let group =
            std::os::unix::fs::MetadataExt::gid(&std::fs::metadata(f).unwrap());
        std::os::unix::fs::chown(f, None, Some(group)).unwrap();
    }),
    ("link added", |f| {
        std::fs::hard_link(f, format!("{f}.new")).unwrap();
    }),
    ("link removed", |f| {
        std::fs::remove_file(format!("{f}.link")).unwrap();
    }),
    ("an attribute", |f| {
        rustix::fs::setxattr(
            f,
            "user.x",
            b"1",
            rustix::fs::XattrFlags::empty(),
        )
        .unwrap();
    }),
    ("renamed twice", |f| {
        std::fs::rename(f, format!("{f}.1")).unwrap();
        std::fs::rename(format!("{f}.1"), format!("{f}.2")).unwrap();
    }),
    ("removed", |f| std::fs::remove_file(f).unwrap()),
    ("opened to write, not written", |f| {
        drop(File::options().write(true).open(f).unwrap());
    }),
];

const LOST: [(&str, Change); 16] = [
    ("written", written),
    ("written, times put back", written_with_its_times_put_back),
    ("written, times put back, new mode", |f| {
        written_with_its_times_put_back(f);
        mode(f, 0o600);
    }),
    ("written, times put back, renamed", |f| {
        written_with_its_times_put_back(f);
        std::fs::rename(f, format!("{f}.1")).unwrap();
    }),
    ("a new mode, then written", |f| {
        mode(f, 0o600);
        written(f);
    }),
    ("a new mode while it is open, then written", |f| {
        let file = File::options().write(true).open(f).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
        file.write_all_at(b"after!", 0).unwrap();
    }),
    // No event tells of a write through a mapping.
    ("mapped and written", |f| mapped(f, |_| ())),
    ("mapped and written, a new mode while it is open", |f| {
        mapped(f, |file| {
            file.set_permissions(Permissions::from_mode(0o600)).unwrap();
        });
    }),
    ("mapped and written, a new mode", |f| {
        mapped(f, |_| ());
        mode(f, 0o600);
    }),
    // A mapping that has ended and had its time put back leaves this.
    ("opened to write, then a new mode", |f| {
        drop(File::options().write(true).open(f).unwrap());
        mode(f, 0o600);
    }),
    ("a new mode, then opened to write", |f| {
        mode(f, 0o600);
        drop(File::options().write(true).open(f).unwrap());
    }),
    ("a new mode while it is open to write", |f| {
        let file = File::options().write(true).open(f).unwrap();
        file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    }),
    // New times look like a write.
    ("touched", |f| run("touch", &[f])),
    ("an old time", |f| run("touch", &["-d", "2001-01-01", f])),
    // The kernel tells of a modified time set alone as of a write.
    ("only its modified time set", |f| run("touch", &["-m", f])),
    ("cut", |f| {
        File::options().write(true).open(f).unwrap().set_len(LEN - 1).unwrap();
    }),
];

#[test]
fn a_large_source_is_read_on_after_a_change_that_leaves_its_bytes() {
    for (name, change) in KEPT {
        let dir = Dir::new("kept");
        let (path, mut source) = dir.source();
        change(&path);
        for _ in 0..2 {
            let read = source.read(0, 6);
            assert_eq!(read.as_deref(), Ok(&b"before"[..]), "{name}");
        }
        // The next write is still seen, whatever name the file has now.
        let now = ["", ".2", ".link"].map(|end| format!("{path}{end}"));
        written(now.iter().find(|p| File::open(p).is_ok()).unwrap());
        assert_eq!(source.read(0, 6), Err(SourceError::Stale), "{name}");
    }
}

#[test]
fn a_large_source_is_stale_after_any_write() {
    for (name, change) in LOST {
        let dir = Dir::new("lost");
        let (path, mut source) = dir.source();
        change(&path);
        for _ in 0..2 {
            let read = source.read(0, 6);
            assert_eq!(read, Err(SourceError::Stale), "{name}");
        }
    }
}

#[test]
fn a_large_source_sees_a_write_between_two_harmless_changes() {
    let dir = Dir::new("between");
    let (path, mut source) = dir.source();
    mode(&path, 0o600);
    assert!(source.read(0, 6).is_ok());
    mode(&path, 0o640);
    written(&path);
    mode(&path, 0o644);
    assert_eq!(source.read(0, 6), Err(SourceError::Stale));
}

#[test]
fn a_large_source_is_read_on_after_every_rename() {
    let dir = Dir::new("renames");
    let (path, mut source) = dir.source();
    for (from, to) in [("", ".1"), (".1", ".2"), (".2", ".3")] {
        std::fs::rename(format!("{path}{from}"), format!("{path}{to}"))
            .unwrap();
        assert_eq!(source.read(0, 6).as_deref(), Ok(&b"before"[..]), "{to}");
    }
}

fn modes_until(done: &AtomicBool, file: &str) {
    while !done.load(Ordering::Relaxed) {
        mode(file, 0o600);
        mode(file, 0o644);
    }
}

#[test]
fn a_large_source_read_while_its_mode_changes_never_goes_stale() {
    let dir = Dir::new("modes");
    let (path, mut source) = dir.source();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| modes_until(&done, &path));
        let reads = (0..50_000).map(|_| source.read(0, 6));
        let failed = reads.filter(Result::is_err).count();
        done.store(true, Ordering::Relaxed);
        assert_eq!(failed, 0);
    });
}

fn new_mode_then(file: &File, long: &[u8]) {
    file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    file.write_all_at(long, 0).unwrap();
}

/// The kernel tells of a long write when it ends, so its first bytes are
/// there before its event is.
#[test]
fn a_large_source_never_reads_a_write_that_follows_a_new_mode() {
    let long = vec![b'N'; 8 << 20];
    for round in 0..40 {
        let dir = Dir::new("follows");
        let (path, mut source) = dir.source();
        let file = File::options().write(true).open(&path).unwrap();
        let reads = std::thread::scope(|scope| {
            scope.spawn(|| new_mode_then(&file, &long));
            let reads = core::iter::from_fn(|| source.read(0, 6).ok());
            reads.collect::<Vec<_>>()
        });
        assert!(reads.iter().all(|read| read == b"before"), "{round}");
    }
}
