//! The fs Driver on a fresh directory, through the real Kernel.

use std::path::PathBuf;

use reovim_host::clock;
use reovim_kernel_interface::{
    Error, Flags, Handle, Kind, Op, Out, Rd, Reply, Rights,
};
use reovim_kernel_runtime::{Heap, Kernel, Limits, ROOT};
use reovim_module_fs::fs;
use reovim_sdk::{decode, encode};

#[path = "fs/appending.rs"]
mod appending;
#[path = "fs/climb.rs"]
mod climb;

/// A directory of its own for one test, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let name = format!("reovim-fs-{}-{test}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("failed fs fixture: {}", self.0.display());
            return;
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Rig {
    dir: Dir,
    kernel: Kernel,
    caller: reovim_kernel_interface::Caller,
    seq: std::cell::Cell<u64>,
    root: Rd,
    directory: reovim_fs_api::Directory,
}

impl Rig {
    fn new(test: &str) -> Self {
        Self::woken(test, None)
    }

    fn woken(test: &str, wake: Option<reovim_host::wake::Sender>) -> Self {
        let dir = Dir::new(test);
        let kernel = Kernel::new(clock::now, Heap::default, Limits::default());
        let (fs, directory) =
            reovim_module_fs::bound_woken(dir.0.to_str().unwrap(), wake);
        kernel.load("fs", fs.module, fs.drivers).unwrap();
        let caller = kernel.caller_new();
        let seq = std::cell::Cell::new(0);
        let mut rig = Self { dir, kernel, caller, seq, root: ROOT, directory };
        let module = rig.lookup(ROOT, "module");
        let home = rig.lookup(module, "fs");
        rig.root = rig.lookup(home, "root");
        rig
    }

    fn submit(&self, op: Op) -> Reply<Out> {
        self.seq.set(self.seq.get() + 1);
        self.kernel.submit(self.caller, self.seq.get(), op)
    }

    fn ok(&self, op: Op) -> Out {
        match self.submit(op) {
            Reply::Ready(Ok(out)) => out,
            other => panic!("expected Ready(Ok), got {other:?}"),
        }
    }

    fn err(&self, op: Op) -> Error {
        match self.submit(op) {
            Reply::Ready(Err(error)) => error,
            other => panic!("expected Ready(Err), got {other:?}"),
        }
    }

    fn lookup(&self, rd: Rd, name: &str) -> Rd {
        match self.ok(Op::Lookup { rd, name: name.to_string() }) {
            Out::Rd(rd) => rd,
            other => panic!("{other:?}"),
        }
    }

    fn open(&self, rd: Rd, rights: Rights) -> Handle {
        match self.ok(Op::Open { rd, rights }) {
            Out::Handle(h) => h,
            other => panic!("{other:?}"),
        }
    }

    fn read(&self, h: Handle) -> Vec<u8> {
        match self.ok(Op::Read { h, at: 0, len: 1024 }) {
            Out::Bytes(bytes) => bytes,
            other => panic!("{other:?}"),
        }
    }

    fn save_status(&self, h: Handle) -> reovim_sdk::store::Status {
        let len = reovim_sdk::store::STATUS_BYTES;
        let Out::Bytes(bytes) = self.ok(Op::Read { h, at: 0, len }) else {
            panic!("save status")
        };
        decode(&bytes).unwrap()
    }

    fn write(&self, h: Handle, bytes: &[u8]) -> u32 {
        match self.ok(Op::Write { h, at: 0, bytes: bytes.to_vec() }) {
            Out::Len(len) => len,
            other => panic!("{other:?}"),
        }
    }

    fn flags(&self, rd: Rd) -> Flags {
        match self.ok(Op::Info { rd }) {
            Out::Info(info) => info.flags,
            other => panic!("{other:?}"),
        }
    }

    fn name(&self, rd: Rd) -> String {
        match self.ok(Op::Info { rd }) {
            Out::Info(info) => info.name.unwrap(),
            other => panic!("{other:?}"),
        }
    }

    /// Kinds of the events after `cursor`, and the next cursor.
    fn since(&self, cursor: u64) -> (Vec<Kind>, u64) {
        match self.ok(Op::Since { cursor }) {
            Out::Events { events, cursor, .. } => {
                (events.iter().map(|e| e.kind).collect(), cursor)
            }
            other => panic!("{other:?}"),
        }
    }

    fn create(&self, h: Handle, name: &str) -> Reply<Out> {
        self.make(h, 0, name)
    }

    fn mkdir(&self, h: Handle, name: &str) -> Reply<Out> {
        self.make(h, 1, name)
    }

    fn make(&self, h: Handle, method: u16, name: &str) -> Reply<Out> {
        let input = encode(&name.to_string());
        self.submit(Op::Call { h, api: fs::hash(), method, input })
    }
}

fn rd_of(reply: Reply<Out>) -> Rd {
    match reply {
        Reply::Ready(Ok(Out::Bytes(bytes))) => decode(&bytes).unwrap(),
        other => panic!("{other:?}"),
    }
}

fn lease2(rig: &Rig, issuer: Handle) -> reovim_sdk::source2::Lease {
    let Out::Bytes(wire) = rig.ok(Op::Call {
        h: issuer,
        api: reovim_sdk::source2::hash(),
        method: 0,
        input: vec![],
    }) else {
        panic!("source/2 lease reply")
    };
    decode(&wire).unwrap()
}

fn gone(rig: &Rig, over: Rd) {
    assert_eq!(rig.err(Op::Info { rd: over }), Error::Invalid);
    assert_eq!(
        rig.err(Op::Open { rd: over, rights: Rights::READ }),
        Error::Invalid
    );
}

#[test]
fn lookup_mirrors_files_and_directories() {
    let rig = Rig::new("lookup");
    std::fs::write(rig.dir.path("a.txt"), b"abc").unwrap();
    std::fs::create_dir(rig.dir.path("sub")).unwrap();

    let file = rig.lookup(rig.root, "a.txt");
    assert_eq!(rig.flags(file), Flags::READ | Flags::WRITE);
    let sub = rig.lookup(rig.root, "sub");
    assert_eq!(rig.flags(sub), Flags::READ | Flags::WRITE | Flags::CONTAINER);
    assert_eq!(
        rig.flags(rig.root),
        Flags::READ | Flags::WRITE | Flags::CONTAINER
    );

    let escape = Op::Lookup { rd: rig.root, name: "..".to_string() };
    assert_eq!(rig.err(escape), Error::Invalid);
    let below_file = Op::Lookup { rd: file, name: "x".to_string() };
    assert_eq!(rig.err(below_file), Error::Unsupported);
}

#[test]
fn children_lists_the_directory_once() {
    let rig = Rig::new("children");
    std::fs::write(rig.dir.path("a"), b"").unwrap();
    std::fs::write(rig.dir.path("b"), b"").unwrap();
    let a = rig.lookup(rig.root, "a");

    let Out::Rds(rds) = rig.ok(Op::Children { rd: rig.root }) else { panic!() };
    let mut names: Vec<String> = rds.iter().map(|r| rig.name(*r)).collect();
    names.sort();
    assert_eq!(names, ["a", "b"]);
    assert!(rds.contains(&a));
}

#[test]
fn read_write_and_a_change_behind_the_driver() {
    let rig = Rig::new("rw");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"abc").unwrap();
    let file = rig.lookup(rig.root, "f");
    let h = rig.open(file, Rights::READ | Rights::WRITE);
    rig.ok(Op::Watch { h, on: true });
    let (_, cursor) = rig.since(0);

    assert_eq!(rig.read(h), b"abc");
    assert_eq!(rig.write(h, b"xyz!"), 4);
    assert_eq!(std::fs::read(&path).unwrap(), b"xyz!");
    let (kinds, cursor) = rig.since(cursor);
    assert_eq!(kinds, [Kind::Modify]);

    // A read after the Driver's own write reports nothing new.
    assert_eq!(rig.read(h), b"xyz!");
    let (kinds, cursor) = rig.since(cursor);
    assert_eq!(kinds, []);

    // The host stamps files with a coarse clock; give it a tick.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&path, b"edited").unwrap();
    assert_eq!(rig.read(h), b"edited");
    let (kinds, _) = rig.since(cursor);
    assert_eq!(kinds, [Kind::Modify]);
}

#[test]
fn a_name_not_on_disk_is_not_an_rd() {
    let rig = Rig::new("new");
    let missing = Op::Lookup { rd: rig.root, name: "new".to_string() };
    assert_eq!(rig.err(missing), Error::Gone);
    assert!(!rig.dir.path("new").exists(), "and nothing was made");

    // The file appears behind the Driver: the same lookup finds it.
    std::fs::write(rig.dir.path("new"), b"first").unwrap();
    let file = rig.lookup(rig.root, "new");
    assert_eq!(rig.flags(file), Flags::READ | Flags::WRITE);
    let h = rig.open(file, Rights::READ | Rights::WRITE);
    assert_eq!(rig.read(h), b"first");

    // And a file taken away before its first read is Gone, not empty.
    let other = rig.dir.path("other");
    std::fs::write(&other, b"x").unwrap();
    let gone = rig.lookup(rig.root, "other");
    let h = rig.open(gone, Rights::READ);
    std::fs::remove_file(&other).unwrap();
    assert_eq!(rig.err(Op::Read { h, at: 0, len: 8 }), Error::Gone);
}

#[test]
fn create_through_call_registers_the_file() {
    let rig = Rig::new("create");
    let h = rig.open(rig.root, Rights::WRITE);

    let made = rd_of(rig.create(h, "new.txt"));
    assert_eq!(rig.name(made), "new.txt");
    assert!(rig.dir.path("new.txt").is_file());
    assert_eq!(rig.lookup(rig.root, "new.txt"), made);

    // A name already on disk is Stale; one the mirror refuses,
    // Invalid. The two answers are what tells a caller which it is.
    assert_eq!(rig.create(h, "new.txt"), Reply::err(Error::Stale));
    assert_eq!(rig.create(h, "bad/name"), Reply::err(Error::Invalid));

    let read_only = rig.open(rig.root, Rights::READ);
    assert_eq!(rig.create(read_only, "x"), Reply::err(Error::Denied));
}

#[test]
fn mkdir_makes_a_directory_that_takes_children() {
    let rig = Rig::new("mkdir");
    let h = rig.open(rig.root, Rights::WRITE);

    let made = rd_of(rig.mkdir(h, "sub"));
    assert_eq!(rig.name(made), "sub");
    assert!(rig.dir.path("sub").is_dir());
    assert_eq!(rig.flags(made), Flags::READ | Flags::WRITE | Flags::CONTAINER);
    assert_eq!(rig.lookup(rig.root, "sub"), made);

    // It is a directory like any other: a file goes in it.
    let below = rig.open(made, Rights::WRITE);
    let file = rd_of(rig.create(below, "deep"));
    assert_eq!(rig.lookup(made, "deep"), file);
    assert!(rig.dir.path("sub/deep").is_file());

    assert_eq!(rig.mkdir(h, "sub"), Reply::err(Error::Stale));
    assert_eq!(rig.create(h, "sub"), Reply::err(Error::Stale));
    assert_eq!(rig.mkdir(h, "a/b"), Reply::err(Error::Invalid));
}

#[test]
fn a_deleted_file_can_be_recreated_through_its_original_handle() {
    let rig = Rig::new("gone");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"abc").unwrap();
    let file = rig.lookup(rig.root, "f");
    let h = rig.open(file, Rights::READ | Rights::WRITE);
    assert_eq!(rig.read(h), b"abc");

    std::fs::remove_file(&path).unwrap();
    let read = || Op::Read { h, at: 0, len: 8 };
    assert_eq!(rig.err(read()), Error::Gone);
    assert_eq!(rig.name(file), "f");
    assert_eq!(rig.err(read()), Error::Gone);
    rig.write(h, b"restored");
    assert_eq!(rig.lookup(rig.root, "f"), file);
    assert_eq!(rig.read(h), b"restored");
    assert_eq!(std::fs::read(&path).unwrap(), b"restored");
}

#[test]
fn a_whole_write_through_a_symlink_keeps_the_link() {
    let rig = Rig::new("symlink");
    let target = rig.dir.path("target");
    std::fs::write(&target, b"old").unwrap();
    std::os::unix::fs::symlink(&target, rig.dir.path("link")).unwrap();
    let link = rig.lookup(rig.root, "link");
    let h = rig.open(link, Rights::READ | Rights::WRITE);
    assert_eq!(rig.write(h, b"new"), 3);
    assert!(
        std::fs::symlink_metadata(rig.dir.path("link")).unwrap().is_symlink()
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
}

#[test]
fn a_background_replacement_reports_bytes_and_completion_then_releases() {
    let rig = Rig::new("background");
    std::fs::write(rig.dir.path("f"), b"before").unwrap();
    let source = rig.lookup(rig.root, "f");
    let h = rig.open(source, Rights::WRITE);
    let output = rig.ok(Op::Call {
        h,
        api: reovim_sdk::store::hash(),
        method: 0,
        input: encode(&b"durable".to_vec()),
    });
    let Out::Bytes(output) = output else { panic!("job rd") };
    let job: Rd = decode(&output).unwrap();
    let held = rig.open(job, Rights::READ);
    rig.ok(Op::Watch { h: held, on: true });
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    loop {
        let status = rig.save_status(held);
        if status.done {
            assert_eq!(status.error, "");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "writer did not finish");
        std::thread::yield_now();
    }
    assert_eq!(std::fs::read(rig.dir.path("f")).unwrap(), b"durable");
    rig.ok(Op::Close { h: held });
    assert_eq!(rig.err(Op::Info { rd: job }), Error::Invalid);
}

#[test]
fn a_background_replacement_wakes_the_owner_when_it_ends() {
    let (sender, mut ready) = reovim_host::wake::pair().unwrap();
    let rig = Rig::woken("background-wake", Some(sender));
    std::fs::write(rig.dir.path("f"), b"before").unwrap();
    let source = rig.lookup(rig.root, "f");
    let h = rig.open(source, Rights::WRITE);
    let output = rig.ok(Op::Call {
        h,
        api: reovim_sdk::store::hash(),
        method: 0,
        input: encode(&b"durable".to_vec()),
    });
    let Out::Bytes(output) = output else { panic!("job rd") };
    let job: Rd = decode(&output).unwrap();
    let held = rig.open(job, Rights::READ);
    rig.ok(Op::Watch { h: held, on: true });
    assert!(
        ready.wait(reovim_rig::DISK_WAIT_MS).unwrap(),
        "the writer ended without a wake"
    );
    let status = rig.save_status(held);
    assert!(status.done);
    assert_eq!(std::fs::read(rig.dir.path("f")).unwrap(), b"durable");
}

/// Start a staged job with `api` method 0 on `rd`, write one part and
/// wait for the wake. Nothing is sealed, so the end of the job cannot be
/// the wake: it is the writer saying it took the part.
fn part_wakes(
    test: &str,
    file: Option<&str>,
    api: reovim_kernel_interface::Hash,
    input: Vec<u8>,
) {
    let (sender, mut ready) = reovim_host::wake::pair().unwrap();
    let rig = Rig::woken(test, Some(sender));
    let target = match file {
        Some(name) => {
            std::fs::write(rig.dir.path(name), b"before").unwrap();
            rig.lookup(rig.root, name)
        }
        None => rig.root,
    };
    let h = rig.open(target, Rights::WRITE);
    let Out::Bytes(wire) = rig.ok(Op::Call { h, api, method: 0, input }) else {
        panic!("stage rd")
    };
    let job: Rd = decode(&wire).unwrap();
    let held = rig.open(job, Rights::READ | Rights::WRITE);
    rig.ok(Op::Write { h: held, at: 0, bytes: b"abc".to_vec() });
    assert!(
        ready.wait(reovim_rig::DISK_WAIT_MS).unwrap(),
        "the writer took a part unheard"
    );
}

#[test]
fn an_atomic_stage_wakes_the_owner_for_each_part() {
    let api = reovim_sdk::store::staging::hash();
    part_wakes("wake-atomic", Some("f"), api, encode(&6_u64));
}

#[test]
fn a_copy_stage_wakes_the_owner_for_each_part() {
    let api = reovim_fs_api::copy::hash();
    part_wakes("wake-copy", Some("f"), api, encode(&6_u64));
}

#[test]
fn a_new_file_stage_wakes_the_owner_for_each_part() {
    let api = reovim_fs_api::creation::hash();
    let file = reovim_fs_api::creation::File { name: "n".into(), length: 6 };
    part_wakes("wake-new", None, api, encode(&file));
}

#[test]
fn leased_source_pins_identity_bounds_reads_and_retires_last_reader() {
    use reovim_sdk::source;

    let rig = Rig::new("source-lease");
    let path = rig.dir.path("source");
    std::fs::write(&path, b"original bytes").unwrap();
    let file = rig.lookup(rig.root, "source");
    let h = rig.open(file, Rights::READ);
    let Out::Bytes(wire) =
        rig.ok(Op::Call { h, api: source::hash(), method: 0, input: vec![] })
    else {
        panic!("lease reply")
    };
    let lease: source::Lease = decode(&wire).unwrap();
    assert_eq!(lease.length, b"original bytes".len() as u64);
    let first = rig.open(lease.over, Rights::READ);
    let second = rig.open(lease.over, Rights::READ);
    assert_eq!(
        rig.err(Op::Open { rd: lease.over, rights: Rights::empty() }),
        Error::Denied
    );
    assert_eq!(rig.read(first), b"original bytes");
    assert_eq!(
        rig.err(Op::Read { h: first, at: 0, len: 65_537 }),
        Error::NoSpace
    );
    assert_eq!(
        rig.ok(Op::Read { h: first, at: u64::MAX, len: 1 }),
        Out::Bytes(vec![])
    );
    let replacement = rig.dir.path("new");
    std::fs::write(&replacement, b"replacement").unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert_eq!(rig.read(first), b"original bytes");
    rig.ok(Op::Close { h: first });
    assert_eq!(rig.read(second), b"original bytes");
    assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
    std::fs::remove_file(&path).unwrap();
    assert_eq!(rig.err(Op::Read { h, at: 0, len: 1 }), Error::Gone);
    assert_eq!(rig.read(second), b"original bytes");
    rig.ok(Op::Close { h: second });
    assert_eq!(
        rig.err(Op::Open { rd: lease.over, rights: Rights::READ }),
        Error::Invalid
    );
}

#[test]
fn source_versions_coexist_and_source1_survives_issuer_close() {
    use reovim_sdk::{source, source2};

    let rig = Rig::new("source-versions");
    std::fs::write(rig.dir.path("word"), b"receive").unwrap();
    let file = rig.lookup(rig.root, "word");
    let Out::Info(info) = rig.ok(Op::Info { rd: file }) else {
        panic!("file info")
    };
    assert_ne!(source::hash(), source2::hash());
    assert!(info.apis.contains(&source::hash()));
    assert!(info.apis.contains(&source2::hash()));

    let issuer = rig.open(file, Rights::READ);
    let Out::Bytes(wire) = rig.ok(Op::Call {
        h: issuer,
        api: source::hash(),
        method: 0,
        input: vec![],
    }) else {
        panic!("source/1 lease reply")
    };
    let lease: source::Lease = decode(&wire).unwrap();
    assert_eq!(lease.length, 7);
    rig.ok(Op::Close { h: issuer });
    let held = rig.open(lease.over, Rights::READ);
    assert_eq!(rig.read(held), b"receive");
    rig.ok(Op::Close { h: held });
    gone(&rig, lease.over);
}

#[test]
fn source2_issuer_close_retires_only_its_unused_lease() {
    let rig = Rig::new("source2-issuers");
    std::fs::write(rig.dir.path("word"), b"receive").unwrap();
    let file = rig.lookup(rig.root, "word");
    let first_issuer = rig.open(file, Rights::READ);
    let second_issuer = rig.open(file, Rights::READ);
    let first = lease2(&rig, first_issuer);
    let second = lease2(&rig, second_issuer);
    assert_ne!(first.over, second.over);
    assert_eq!(first.length, 7);
    assert_eq!(second.length, 7);

    rig.ok(Op::Close { h: first_issuer });
    gone(&rig, first.over);
    assert_eq!(rig.flags(second.over), Flags::READ);
    let reader = rig.open(second.over, Rights::READ);
    assert_eq!(rig.read(reader), b"receive");
    rig.ok(Op::Close { h: second_issuer });
    assert_eq!(rig.read(reader), b"receive");
    rig.ok(Op::Close { h: reader });
    gone(&rig, second.over);
}

#[test]
fn source2_readers_keep_claimed_bytes_until_the_last_close() {
    let rig = Rig::new("source2-readers");
    std::fs::write(rig.dir.path("word"), b"playing").unwrap();
    let file = rig.lookup(rig.root, "word");
    let issuer = rig.open(file, Rights::READ);
    let lease = lease2(&rig, issuer);
    let first = rig.open(lease.over, Rights::READ);
    let second = rig.open(lease.over, Rights::READ);
    rig.ok(Op::Close { h: issuer });

    assert_eq!(rig.read(first), b"playing");
    rig.ok(Op::Close { h: first });
    assert_eq!(rig.read(second), b"playing");
    assert_eq!(rig.flags(lease.over), Flags::READ);
    rig.ok(Op::Close { h: second });
    gone(&rig, lease.over);
}

#[test]
fn source2_denied_first_open_leaves_lease_with_issuer() {
    let rig = Rig::new("source2-denied");
    std::fs::write(rig.dir.path("word"), b"receive").unwrap();
    let file = rig.lookup(rig.root, "word");
    let issuer = rig.open(file, Rights::READ);
    let lease = lease2(&rig, issuer);
    assert_eq!(
        rig.err(Op::Open { rd: lease.over, rights: Rights::WRITE }),
        Error::Denied
    );
    assert_eq!(rig.flags(lease.over), Flags::READ);
    rig.ok(Op::Close { h: issuer });
    gone(&rig, lease.over);
}

#[test]
fn source2_unused_closes_reuse_the_native_lease_budget() {
    const LEASE_LIMIT: usize = 64;

    let rig = Rig::new("source2-budget");
    std::fs::write(rig.dir.path("word"), b"receive").unwrap();
    let file = rig.lookup(rig.root, "word");
    for _ in 0..=LEASE_LIMIT {
        let issuer = rig.open(file, Rights::READ);
        let lease = lease2(&rig, issuer);
        assert_eq!(lease.length, 7);
        rig.ok(Op::Close { h: issuer });
        gone(&rig, lease.over);
    }
    let issuer = rig.open(file, Rights::READ);
    let lease = lease2(&rig, issuer);
    let held = rig.open(lease.over, Rights::READ);
    rig.ok(Op::Close { h: issuer });
    assert_eq!(rig.read(held), b"receive");
    rig.ok(Op::Close { h: held });
    gone(&rig, lease.over);
}

#[test]
fn leased_source_detects_in_place_change_even_with_restored_mtime() {
    use reovim_sdk::source;

    let rig = Rig::new("source-stale");
    let path = rig.dir.path("source");
    std::fs::write(&path, b"before").unwrap();
    let file = rig.lookup(rig.root, "source");
    let h = rig.open(file, Rights::READ);
    let Out::Bytes(wire) =
        rig.ok(Op::Call { h, api: source::hash(), method: 0, input: vec![] })
    else {
        panic!("lease reply")
    };
    let lease: source::Lease = decode(&wire).unwrap();
    let held = rig.open(lease.over, Rights::READ);
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, b"after!").unwrap();
    let native = std::fs::File::options().write(true).open(&path).unwrap();
    native.set_times(std::fs::FileTimes::new().set_modified(mtime)).unwrap();
    assert_eq!(rig.err(Op::Read { h: held, at: 0, len: 6 }), Error::Stale);
    assert_eq!(rig.err(Op::Read { h: held, at: 0, len: 0 }), Error::Stale);
    rig.ok(Op::Close { h: held });
}

#[test]
fn leased_large_source_reads_only_requested_positions() {
    use reovim_sdk::source;
    use std::io::{Seek, SeekFrom, Write};

    let rig = Rig::new("source-large");
    let path = rig.dir.path("large");
    let mut native = std::fs::File::create(&path).unwrap();
    native.set_len(100_000_000).unwrap();
    native.write_all(b"start").unwrap();
    native.seek(SeekFrom::Start(99_999_997)).unwrap();
    native.write_all(b"end").unwrap();
    let file = rig.lookup(rig.root, "large");
    let h = rig.open(file, Rights::READ);
    let Out::Bytes(wire) =
        rig.ok(Op::Call { h, api: source::hash(), method: 0, input: vec![] })
    else {
        panic!("lease reply")
    };
    let lease: source::Lease = decode(&wire).unwrap();
    let held = rig.open(lease.over, Rights::READ);
    assert_eq!(lease.length, 100_000_000, "fixture extent");
    assert_eq!(
        rig.ok(Op::Read { h: held, at: 0, len: 5 }),
        Out::Bytes(b"start".to_vec())
    );
    assert_eq!(
        rig.ok(Op::Read { h: held, at: 50_000_000, len: 4 }),
        Out::Bytes(vec![0; 4])
    );
    assert_eq!(
        rig.ok(Op::Read { h: held, at: 99_999_997, len: 10 }),
        Out::Bytes(b"end".to_vec())
    );
    rig.ok(Op::Close { h: held });
}

#[test]
fn staged_jobs_guard_offsets_length_and_install_only_after_seal() {
    use reovim_sdk::store;
    use std::os::unix::fs::MetadataExt as _;
    let rig = Rig::new("staged");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"before").unwrap();
    let source = rig.lookup(rig.root, "f");
    let h = rig.open(source, Rights::WRITE);
    let Out::Bytes(wire) = rig.ok(Op::Call {
        h,
        api: store::staging::hash(),
        method: 0,
        input: encode(&6_u64),
    }) else {
        panic!("stage rd")
    };
    let job: Rd = decode(&wire).unwrap();
    let held = rig.open(job, Rights::READ | Rights::WRITE);
    assert_eq!(rig.write(held, b"abc"), 3);
    assert_eq!(
        rig.err(Op::Call {
            h: held,
            api: store::staged::hash(),
            method: 0,
            input: vec![],
        }),
        Error::Invalid
    );
    assert_eq!(
        rig.err(Op::Write { h: held, at: 0, bytes: b"retry".to_vec() }),
        Error::Invalid
    );
    assert_eq!(
        rig.err(Op::Write { h: held, at: 3, bytes: b"overflow".to_vec() }),
        Error::Invalid
    );
    assert_eq!(
        rig.err(Op::Write { h, at: 0, bytes: b"overlap".to_vec() }),
        Error::Busy
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    rig.ok(Op::Write { h: held, at: 3, bytes: b"def".to_vec() });
    let deadline = std::time::Instant::now() + reovim_rig::DISK_WAIT;
    loop {
        match rig.submit(Op::Call {
            h: held,
            api: store::staged::hash(),
            method: 0,
            input: vec![],
        }) {
            Reply::Ready(Ok(_)) => break,
            Reply::Ready(Err(Error::Busy)) => std::thread::yield_now(),
            other => panic!("seal: {other:?}"),
        }
        assert!(std::time::Instant::now() < deadline);
    }
    loop {
        let status = rig.save_status(held);
        if status.done {
            assert_eq!(status.error, "");
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"abcdef");
    let saved = rig.dir.path("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    let Out::Bytes(wire) = rig.ok(Op::Call {
        h: held,
        api: reovim_fs_api::installed::hash(),
        method: 0,
        input: vec![],
    }) else {
        panic!("installed identity")
    };
    let id: reovim_fs_api::entry::Identity = decode(&wire).unwrap();
    let saved = std::fs::metadata(saved).unwrap();
    assert_eq!((id.device, id.number), (saved.dev(), saved.ino()));
    rig.ok(Op::Close { h: held });
    assert_eq!(rig.err(Op::Info { rd: job }), Error::Invalid);
}

#[test]
fn injected_directory_identity_uses_owned_nodes_without_disk_probing() {
    let rig = Rig::new("directory-identity");
    std::fs::create_dir(rig.dir.path("sub")).unwrap();
    std::fs::write(rig.dir.path("file"), b"value").unwrap();
    let sub = rig.lookup(rig.root, "sub");
    let file = rig.lookup(rig.root, "file");
    assert_eq!(
        (rig.directory)(rig.root).unwrap(),
        rig.dir.0.to_str().unwrap().as_bytes(),
    );
    std::fs::remove_dir(rig.dir.path("sub")).unwrap();
    assert_eq!(
        (rig.directory)(sub).unwrap(),
        rig.dir.path("sub").to_str().unwrap().as_bytes(),
    );
    assert_eq!((rig.directory)(file), Err(Error::Unsupported));
    assert_eq!((rig.directory)(Rd(u64::MAX)), Err(Error::Invalid));
}

#[test]
fn native_lookup_maps_lexical_paths_inside_the_grant() {
    use reovim_fs_api::fs_native;
    let rig = Rig::new("native-lookup");
    std::fs::create_dir(rig.dir.path("sub")).unwrap();
    std::fs::write(rig.dir.path("note"), b"native").unwrap();
    let h = rig.open(rig.root, Rights::READ);
    let lookup = |path: &str| Op::Call {
        h,
        api: fs_native::hash(),
        method: 0,
        input: encode(&path.to_string()),
    };
    let native = rig.dir.0.to_str().unwrap();
    let Out::Bytes(bytes) = rig.ok(lookup(&format!("{native}/sub/../note")))
    else {
        panic!("lookup result")
    };
    let note: Rd = decode(&bytes).unwrap();
    assert_eq!(note, rig.lookup(rig.root, "note"));
    let read = rig.open(note, Rights::READ);
    assert_eq!(rig.read(read), b"native");
    assert_eq!(rig.err(lookup(&format!("{native}/../outside"))), Error::Denied);
    assert_eq!(rig.err(lookup(&format!("{native}-other/note"))), Error::Denied);
    assert_eq!(rig.err(lookup("/../../outside")), Error::Denied);
    assert_eq!(rig.err(lookup("relative")), Error::Invalid);
    assert_eq!(rig.err(lookup(&format!("{native}/missing"))), Error::Gone);
    // The same directory through a link, and a link beside it.
    let link = format!("{native}-link");
    std::os::unix::fs::symlink(native, &link).unwrap();
    let linked = rig.ok(lookup(&format!("{link}/note")));
    let beside = rig.err(lookup(&format!("{link}/../note")));
    std::fs::remove_file(&link).unwrap();
    assert_eq!((linked, beside), (Out::Bytes(bytes), Error::Denied));
    let malformed = Op::Call {
        h,
        api: fs_native::hash(),
        method: 0,
        input: vec![1, 0, 0, 0, 255],
    };
    assert_eq!(rig.err(malformed), Error::Invalid);
}

fn unclaimed_copy(rig: &Rig, rights: Rights) -> Rd {
    use reovim_fs_api::creation;
    let h = rig.open(rig.root, rights);
    let file = creation::File { name: "copy".into(), length: 4 };
    let Out::Bytes(wire) = rig.ok(Op::Call {
        h,
        api: creation::hash(),
        method: 0,
        input: encode(&file),
    }) else {
        panic!("expected a copy job")
    };
    let rd: Rd = decode(&wire).unwrap();
    rig.ok(Op::Close { h });
    rd
}

#[test]
fn ordinary_creation_allows_open_after_issuer_close() {
    let rig = Rig::new("ordinary-copy");
    let rd = unclaimed_copy(&rig, Rights::WRITE);
    let held = rig.open(rd, Rights::READ | Rights::WRITE);
    assert_eq!(rig.write(held, b"mine"), 4);
    rig.ok(Op::Close { h: held });
    assert!(!rig.dir.path("copy").exists());
}

#[test]
fn closing_the_issuer_discards_an_unopened_copy() {
    let rig = Rig::new("lost-copy");
    let rd = unclaimed_copy(&rig, Rights::WRITE | Rights::LINK);
    assert_eq!(rig.err(Op::Info { rd }), Error::Invalid);
    assert!(!rig.dir.path("copy").exists());
}

/// Its file would be busy for as long as nobody can open the job.
#[test]
fn closing_the_issuer_discards_an_unopened_guarded_stage() {
    let rig = Rig::new("lost-stage");
    std::fs::write(rig.dir.path("f"), b"old").unwrap();
    let rd = unclaimed_stage(&rig);
    assert_eq!(rig.err(Op::Info { rd }), Error::Invalid);
    unclaimed_stage(&rig);
    assert_eq!(std::fs::read(rig.dir.path("f")).unwrap(), b"old");
}

fn unclaimed_stage(rig: &Rig) -> Rd {
    use reovim_sdk::store::{guarded, version};
    let rights = Rights::READ | Rights::WRITE | Rights::LINK;
    let h = rig.open(rig.lookup(rig.root, "f"), rights);
    let call =
        |api, method, input| match rig.ok(Op::Call { h, api, method, input }) {
            Out::Bytes(wire) => wire,
            _ => panic!("no reply"),
        };
    let expected = decode(&call(version::hash(), 0, vec![])).unwrap();
    let stage = encode(&guarded::Stage { expected, length: 4 });
    let rd = decode(&call(guarded::hash(), 1, stage)).unwrap();
    rig.ok(Op::Close { h });
    rd
}

#[test]
fn an_older_caller_cannot_start_or_seal_a_copy_it_cannot_read() {
    use reovim_fs_api::{copy, creation};
    use reovim_kernel_interface::Decl;
    use reovim_sdk::store;

    let rig = Rig::new("old-copy");
    let path = rig.dir.path("before");
    std::fs::write(&path, b"old").unwrap();
    let file = rig.open(rig.lookup(rig.root, "before"), Rights::WRITE);
    let dir = rig.open(rig.root, Rights::WRITE);
    let create = creation::File { name: "after".into(), length: 0 };
    let refused = |h, mut api: Decl, input| {
        api.ver = 1;
        assert_eq!(
            rig.err(Op::Call { h, api: api.hash(), method: 0, input }),
            Error::Unsupported
        );
    };
    refused(dir, creation::decl(), encode(&create));
    refused(file, copy::decl(), encode(&0_u64));
    refused(file, store::staging::decl(), encode(&0_u64));

    let Out::Bytes(wire) = rig.ok(Op::Call {
        h: dir,
        api: creation::hash(),
        method: 0,
        input: encode(&create),
    }) else {
        panic!("new copy job");
    };
    let job = rig.open(decode(&wire).unwrap(), Rights::WRITE);
    refused(job, store::staged::decl(), vec![]);
    rig.ok(Op::Close { h: job });
    rig.ok(Op::Close { h: file });
    rig.ok(Op::Close { h: dir });
    assert_eq!(std::fs::read(path).unwrap(), b"old");
    assert!(!rig.dir.path("after").exists());
}

#[test]
fn a_guarded_job_starts_only_over_the_version_it_was_given() {
    use reovim_sdk::store::{CHANGED, guarded, version};
    let rig = Rig::new("guarded");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"before").unwrap();
    let source = rig.lookup(rig.root, "f");
    let h = rig.open(source, Rights::READ | Rights::WRITE);
    let call = |api, method, input| {
        let Out::Bytes(wire) = rig.ok(Op::Call { h, api, method, input })
        else {
            panic!("no reply")
        };
        wire
    };
    let capture = || decode::<u64>(&call(version::hash(), 0, vec![])).unwrap();
    let begun = |expected| {
        let bytes = b"after".to_vec();
        let whole = encode(&guarded::Replace { expected, bytes });
        let staged = encode(&guarded::Stage { expected, length: 0 });
        [(0, whole, Rights::READ), (1, staged, Rights::READ | Rights::WRITE)]
            .map(|(method, input, rights)| {
                let job = decode(&call(guarded::hash(), method, input));
                rig.open(job.unwrap(), rights)
            })
    };
    let opened = capture();
    std::fs::write(&path, b"theirs").unwrap();
    std::fs::File::options()
        .append(true)
        .open(&path)
        .unwrap()
        .set_len(4)
        .unwrap();
    for job in begun(opened) {
        let status = rig.save_status(job);
        assert_eq!((status.done, status.error.as_str()), (true, CHANGED));
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"thei");
}
