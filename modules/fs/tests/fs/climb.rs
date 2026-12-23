//! `..` as the system finds it, by path and from a directory.

use reovim_fs_api::{above, fs_native};
use reovim_kernel_interface::{
    Error, Handle, Hash, Op, Out, Rd, Reply, Rights,
};
use reovim_sdk::{decode, encode};

use super::Rig;

/// `rig` with `sub/deep`, `link` to it, `out` out of the root, `gone` to
/// nowhere, `self` to itself, and `note` and `sub/note`.
fn linked(test: &str) -> (Rig, String) {
    let rig = Rig::new(test);
    std::fs::create_dir_all(rig.dir.path("sub/deep")).unwrap();
    for (to, name) in [("sub/deep", "link"), ("/", "out"), ("nowhere", "gone")]
    {
        std::os::unix::fs::symlink(to, rig.dir.path(name)).unwrap();
    }
    std::os::unix::fs::symlink("self", rig.dir.path("self")).unwrap();
    std::fs::write(rig.dir.path("note"), b"outer").unwrap();
    std::fs::write(rig.dir.path("sub/note"), b"inner").unwrap();
    let native = String::from(rig.dir.0.to_str().unwrap());
    (rig, native)
}

fn called(
    rig: &Rig,
    h: Handle,
    api: Hash,
    input: Vec<u8>,
) -> Result<Rd, Error> {
    match rig.submit(Op::Call { h, api, method: 0, input }) {
        Reply::Ready(Ok(Out::Bytes(bytes))) => Ok(decode(&bytes).unwrap()),
        Reply::Ready(Err(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn native_lookup_parent_components_are_what_the_system_finds() {
    let (rig, native) = linked("native-climb");
    let h = rig.open(rig.root, Rights::READ);
    let lookup = |at: Handle, path: String| {
        called(&rig, at, fs_native::hash(), encode(&path))
    };
    let sub = rig.lookup(rig.root, "sub");
    for (name, dir) in [
        ("link/../note", sub),
        ("sub/deep/../note", sub),
        ("sub/../note", rig.root),
        ("sub/./note", sub),
        ("link/../../note", rig.root),
    ] {
        let found = lookup(h, format!("{native}/{name}"));
        assert_eq!(found, Ok(rig.lookup(dir, "note")), "{name}");
    }
    for (name, error) in [
        ("gone/../note", Error::Gone),
        ("missing/../note", Error::Gone),
        ("self/../note", Error::Gone),
        ("note/../note", Error::Gone),
        ("out/../note", Error::Denied),
    ] {
        let found = lookup(h, format!("{native}/{name}"));
        assert_eq!(found, Err(error), "{name}");
    }
    let child = rig.open(rig.lookup(rig.root, "link"), Rights::READ);
    let found = lookup(child, format!("{native}/note"));
    assert_eq!(found, Err(Error::Unsupported));
}

#[test]
fn above_is_the_directory_the_system_finds_or_a_refusal() {
    let (rig, _) = linked("above");
    let above = |rd: Rd| {
        called(&rig, rig.open(rd, Rights::READ), above::hash(), vec![])
    };
    let sub = rig.lookup(rig.root, "sub");
    let link = rig.lookup(rig.root, "link");
    assert_eq!(above(sub), Ok(rig.root));
    assert_eq!(above(rig.lookup(sub, "deep")), Ok(sub));
    assert_eq!(above(link), Ok(sub));
    // Below a link the names stay the ones it was reached by.
    std::fs::create_dir(rig.dir.path("sub/deep/in")).unwrap();
    assert_eq!(above(rig.lookup(link, "in")), Ok(link));
    std::fs::remove_dir(rig.dir.path("sub/deep/in")).unwrap();
    for outside in [rig.root, rig.lookup(rig.root, "out")] {
        assert_eq!(above(outside), Err(Error::Invalid));
    }
    // A directory seen before, and gone or a file since.
    std::fs::remove_dir(rig.dir.path("sub/deep")).unwrap();
    assert_eq!(above(link), Err(Error::Gone));
    std::fs::write(rig.dir.path("sub/deep"), b"").unwrap();
    assert_eq!(above(link), Err(Error::Gone));
}

#[test]
fn a_path_through_the_root_twice_starts_at_the_first() {
    let (rig, native) = linked("native-twice");
    std::os::unix::fs::symlink(".", rig.dir.path("again")).unwrap();
    let other = format!("{native}-link");
    std::os::unix::fs::symlink(&native, &other).unwrap();
    let h = rig.open(rig.root, Rights::READ);
    let again = rig.lookup(rig.root, "again");
    let found = [&native, &other].map(|root| {
        let path = encode(&format!("{root}/again/note"));
        called(&rig, h, fs_native::hash(), path)
    });
    std::fs::remove_file(&other).unwrap();
    assert_eq!(found, [Ok(rig.lookup(again, "note")); 2]);
}
