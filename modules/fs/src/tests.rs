extern crate std;

use super::*;
use core::cell::Cell;
use reovim_kernel_interface::{Handle, Op, Out, Outcome, Token};
use std::path::PathBuf;

#[derive(Default)]
struct CallsForTest {
    next: Cell<u64>,
    create_on_change: Cell<Option<PathBuf>>,
}

impl Calls for CallsForTest {
    fn register(
        &self,
        _: DriverId,
        _: Rd,
        _: Option<&str>,
    ) -> Result<Rd, Error> {
        self.next.set(self.next.get() + 1);
        Ok(Rd(self.next.get()))
    }
    fn name(&self, _: Rd, _: Option<&str>) -> Result<(), Error> {
        unreachable!()
    }
    fn report(&self, _: Rd, _: Flags, _: &[Decl]) -> Result<(), Error> {
        Ok(())
    }
    fn unregister(&self, _: Rd) -> Result<(), Error> {
        Ok(())
    }
    fn changed(&self, _: Rd, _: Kind) -> Result<(), Error> {
        if let Some(path) = self.create_on_change.take() {
            std::fs::write(path, b"").unwrap();
        }
        Ok(())
    }
    fn done(&self, _: Token, _: Outcome) -> Result<(), Error> {
        unreachable!()
    }
    fn open(&self, _: Rd, _: Rights) -> Result<Handle, Error> {
        unreachable!()
    }
    fn submit(&self, _: Op) -> Reply<Out> {
        unreachable!()
    }
}

struct Directory(PathBuf);

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn agrees(fs: &Fs) {
    let expected: BTreeMap<_, _> = fs
        .nodes
        .borrow()
        .iter()
        .map(|(rd, node)| (node.path.clone(), *rd))
        .collect();
    assert_eq!(*fs.by_path.borrow(), expected);
    for (path, rd) in expected {
        assert_eq!(fs.known(&path), Some(rd));
    }
}

#[test]
fn missing_paths_retain_their_index_through_rename_and_directory_loss() {
    let dir = Directory(
        std::env::temp_dir()
            .join(alloc::format!("reovim-fs-index-{}", std::process::id())),
    );
    std::fs::create_dir_all(&dir.0).unwrap();
    let fs = Fs::new(dir.0.to_str().unwrap().into());
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let file = fs.make(&ctx, root, "one", false).unwrap();
    assert_eq!(fs.child(&ctx, root, "one"), Ok(file));
    agrees(&fs);

    std::fs::rename(dir.0.join("one"), dir.0.join("two")).unwrap();
    assert_eq!(fs.check(&ctx, file), Err(Error::Gone));
    assert_eq!(fs.known(&join(&fs.root, "one")), Some(file));
    let renamed = fs.child(&ctx, root, "two").unwrap();
    assert_ne!(renamed, file);
    agrees(&fs);

    std::fs::remove_file(dir.0.join("two")).unwrap();
    assert_eq!(fs.check(&ctx, renamed), Err(Error::Gone));
    assert_eq!(fs.known(&join(&fs.root, "two")), Some(renamed));
    agrees(&fs);

    let tree = fs.make(&ctx, root, "tree", true).unwrap();
    let leaf = fs.make(&ctx, tree, "leaf", false).unwrap();
    let neighbour = fs.make(&ctx, root, "tree-neighbour", false).unwrap();
    agrees(&fs);
    std::fs::remove_dir_all(dir.0.join("tree")).unwrap();
    assert_eq!(fs.check(&ctx, leaf), Err(Error::Gone));
    assert_eq!(fs.known(&join(&fs.root, "tree")), Some(tree));
    assert_eq!(fs.known(&join(&fs.root, "tree/leaf")), Some(leaf));
    assert_eq!(fs.known(&join(&fs.root, "tree-neighbour")), Some(neighbour));
    agrees(&fs);
}

#[test]
fn a_path_scan_registers_only_a_later_selected_path() {
    let dir = Directory(
        std::env::temp_dir()
            .join(alloc::format!("reovim-fs-scan-{}", std::process::id())),
    );
    std::fs::create_dir_all(dir.0.join("nested")).unwrap();
    std::fs::write(dir.0.join("nested/file"), b"data").unwrap();
    let fs = Fs::new(dir.0.to_str().unwrap().into());
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let page = scan::Api::scan(
        &fs,
        &ctx,
        root,
        scan::Scan { root, from: String::new() },
    )
    .unwrap();
    assert_eq!(page.paths, ["nested/file"]);
    assert_eq!(page.next, "");
    assert_eq!(fs.known(&join(&fs.root, "nested")), None);
    assert_eq!(fs.known(&join(&fs.root, "nested/file")), None);
    let nested = fs.child(&ctx, root, "nested").unwrap();
    let file = fs.child(&ctx, nested, "file").unwrap();
    assert_eq!(fs.path(file).unwrap().0, join(&fs.root, "nested/file"));
    agrees(&fs);
}

impl Directory {
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }
}

fn scan_dir(name: &str) -> Directory {
    let path = std::env::temp_dir()
        .join(alloc::format!("reovim-fs-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    Directory(path)
}

#[test]
fn path_scan_resumes_nested_pages_and_refuses_missing_anchors() {
    let dir = scan_dir("scan-pages");
    std::fs::create_dir_all(dir.path("outer/inner")).unwrap();
    let expected: std::collections::BTreeSet<_> =
        (0..2050).map(|n| format!("outer/inner/file-{n}")).collect();
    for path in &expected {
        std::fs::write(dir.path(path), b"").unwrap();
    }
    std::fs::write(dir.path(".hidden"), b"").unwrap();
    let driver = Fs::new(dir.path(""));
    let first = driver.scan_page(&dir.path(""), "").unwrap();
    let anchor = first.paths.last().unwrap().clone();
    assert_ne!(first.next, "");
    driver.listings.borrow_mut().clear();
    let mut actual: std::collections::BTreeSet<_> =
        first.paths.iter().cloned().collect();
    let mut from = first.next.clone();
    while !from.is_empty() {
        let page = driver.scan_page(&dir.path(""), &from).unwrap();
        for path in page.paths {
            assert!(actual.insert(path), "a path appeared on two pages");
        }
        from = page.next;
    }
    let mut expected = expected;
    expected.insert(".hidden".into());
    assert_eq!(actual, expected);
    std::fs::remove_file(dir.path(&anchor)).unwrap();
    assert!(matches!(
        driver.scan_page(&dir.path(""), &first.next),
        Err(Error::Stale),
    ));
}

#[test]
fn path_scan_refuses_invalid_tokens_and_cumulative_bounds() {
    let dir = scan_dir("scan-bounds");
    std::fs::write(dir.path("one"), b"").unwrap();
    std::fs::write(dir.path("two"), b"").unwrap();
    let driver = Fs::new(dir.path(""));
    for from in ["broken", "1\0x\0bad\0one", "1\0bad\0bad\0../one"] {
        assert!(matches!(
            driver.scan_page(&dir.path(""), from),
            Err(Error::Invalid),
        ));
    }
    let mut names = host::names(&dir.path(""), 16, 1024).unwrap();
    names.sort();
    let anchor = names[0].clone();
    for (visited, files, bytes) in
        [(65_536, 1, 20), (16_385, 16_384, 20), (2, 1, 16_777_216)]
    {
        let from =
            format!("v2\0{visited}\0{files}\0{bytes}\00\00\00\0{anchor}");
        assert!(matches!(
            driver.scan_page(&dir.path(""), &from),
            Err(Error::NoSpace),
        ));
    }
}

#[test]
fn changed_directory_names_are_rebuilt_without_rewinding_the_token() {
    let dir = scan_dir("scan-changed");
    for index in 0..257 {
        std::fs::write(dir.path(&alloc::format!("file{index:04}")), b"")
            .unwrap();
    }
    let driver = Fs::new(dir.path(""));
    let first = driver.scan_page(&dir.path(""), "").unwrap();
    assert_eq!(first.paths.last().unwrap(), "file0255");
    std::fs::write(dir.path("file0255-extra"), b"").unwrap();
    std::fs::write(dir.path("before"), b"").unwrap();
    let root = std::fs::File::open(&dir.0).unwrap();
    let time = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
    root.set_modified(time).unwrap();
    let next = driver.scan_page(&dir.path(""), &first.next).unwrap();
    assert_eq!(next.paths, ["file0255-extra", "file0256"]);
    assert_eq!(next.next, "");
}

#[test]
fn members_observe_the_version_before_enumeration() {
    use reovim_fs_api::members::Api as _;
    let dir = scan_dir("members-order");
    let fs = Fs::new(dir.path(""));
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let reader = members::Reader { fs: &fs, cookie: 1 };
    reader.version(&ctx, root).unwrap();
    std::fs::write(dir.path("before"), b"").unwrap();
    // Observing the changed version emits Modify. Create one more
    // entry right then so only a subsequent enumeration can see it.
    ctx.create_on_change.set(Some(dir.0.join("during")));
    let page = reader.first(&ctx, root).unwrap();
    assert!(page.items.iter().any(|item| item.name == "during"));
}

#[test]
fn a_failed_operation_is_never_busy_and_a_save_says_what_it_is() {
    use reovim_host::Error::{Busy, Io};
    assert_eq!(map(Busy), Error::Busy);
    assert_eq!(map(Io), Error::Closed);
    assert_eq!(saves::cause(Io.into()), "I/O error");
    // A start that failed for good has ended, with the same words.
    let (_, status) = saves::started(Err(Io), saves::pending()).unwrap();
    assert!(status.done);
    assert_eq!(status.error, "I/O error");
    let busy = saves::started(Err(Busy), saves::pending());
    assert_eq!(busy.err(), Some(Error::Busy));
}

#[test]
fn a_directory_that_cannot_be_read_is_neither_missing_nor_empty() {
    use reovim_fs_api::members::Api as _;
    let dir = scan_dir("failed-directory");
    std::fs::create_dir(dir.0.join("sub")).unwrap();
    let fs = Fs::new(dir.path(""));
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let sub = fs.child(&ctx, root, "sub").unwrap();
    // The system fails at a long name and at a link to itself, as a broken
    // disk does. The link has a row all the same: `inspect` tells of it.
    std::fs::remove_dir(dir.0.join("sub")).unwrap();
    std::os::unix::fs::symlink("sub", dir.0.join("sub")).unwrap();
    let long = "n".repeat(300);
    assert_eq!(fs.child(&ctx, root, &long), Err(Error::Closed));
    assert_eq!(fs.child(&ctx, root, "sub"), Ok(sub));
    assert_eq!(fs.child(&ctx, sub, ""), Err(Error::Closed));
    let reader = members::Reader { fs: &fs, cookie: 1 };
    assert_eq!(reader.first(&ctx, sub).err(), Some(Error::Closed));
}

#[test]
fn a_directory_of_one_name_more_than_a_page_lists_them_all() {
    use reovim_fs_api::members::Api as _;
    let dir = scan_dir("members-pages");
    for n in 0..257_u32 {
        std::fs::write(dir.path(&alloc::format!("{n}")), b"").unwrap();
    }
    let fs = Fs::new(dir.path(""));
    let ctx = CallsForTest::default();
    fs.start(&ctx, Rd(0)).unwrap();
    let root = fs.known(&fs.root).unwrap();
    let reader = members::Reader { fs: &fs, cookie: 1 };
    let mut page = reader.first(&ctx, root).unwrap();
    let mut names = alloc::collections::BTreeSet::new();
    names.extend(page.items.into_iter().map(|item| item.name));
    while page.more {
        page = reader.more(&ctx, root).unwrap();
        names.extend(page.items.into_iter().map(|item| item.name));
    }
    assert_eq!(names.len(), 257);
}
