//! Page work pressure resumes before an unprocessed entry.

extern crate std;
use super::*;

#[test]
fn exhausted_work_pages_but_an_oversized_entry_refuses() {
    let root = std::env::temp_dir()
        .join(alloc::format!("reovim-scan-work-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join(".gitignore"), "not-a-real-file\n").unwrap();
    std::fs::write(root.join("a"), "a").unwrap();
    std::fs::write(root.join("b"), "b").unwrap();
    let root = root.to_str().unwrap();
    let fs = Fs::new(root.into());
    let mut walk = Walk::new(&fs, root, position("").unwrap()).unwrap();
    let (prefix, name) = next(&mut walk.stack).unwrap();
    walk.scanned(&fs, &prefix, &name).unwrap();
    walk.work = 0;
    let first = page(&fs, walk).unwrap();
    assert_eq!(first.paths, [".gitignore"]);
    assert_ne!(first.next, "");
    let second = fs.scan_page(root, &first.next).unwrap();
    assert_eq!(second.paths, ["a", "b"]);
    assert_eq!(second.next, "");
    let mut walk = Walk::new(&fs, root, position("").unwrap()).unwrap();
    walk.work = 0;
    assert!(matches!(page(&fs, walk), Err(Error::NoSpace)));
    let mut walk = Walk::new(&fs, root, position("").unwrap()).unwrap();
    walk.position.files = FILES;
    assert!(matches!(page(&fs, walk), Err(Error::NoSpace)));
    std::fs::remove_dir_all(root).unwrap();
}
