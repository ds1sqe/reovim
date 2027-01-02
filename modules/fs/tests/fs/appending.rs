//! Bytes put behind what a file has.

use std::os::unix::fs::PermissionsExt as _;

use reovim_kernel_interface::{Error, Handle, Kind, Op, Out, Reply, Rights};
use reovim_sdk::store::{appending, staging};
use reovim_sdk::{decode, encode};

use super::Rig;

fn append(rig: &Rig, h: Handle, bytes: &[u8]) -> Result<u32, Error> {
    let api = appending::hash();
    let input = encode(&bytes.to_vec());
    match rig.submit(Op::Call { h, api, method: 0, input }) {
        Reply::Ready(Ok(Out::Bytes(said))) => Ok(decode(&said).unwrap()),
        Reply::Ready(Err(error)) => Err(error),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_append_goes_behind_what_the_file_has_and_is_told() {
    let rig = Rig::new("append");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"one").unwrap();
    let h = rig.open(rig.lookup(rig.root, "f"), Rights::READ | Rights::WRITE);
    rig.ok(Op::Watch { h, on: true });
    assert_eq!(rig.read(h), b"one");
    std::fs::write(&path, b"one more").unwrap();
    assert_eq!(rig.read(h), b"one more");
    let (_, cursor) = rig.since(0);
    assert_eq!(append(&rig, h, b" and mine"), Ok(9));
    assert_eq!(std::fs::read(&path).unwrap(), b"one more and mine");
    assert_eq!(rig.since(cursor).0, [Kind::Modify]);
}

#[test]
fn a_refused_append_changes_nothing() {
    let rig = Rig::new("append-refused");
    let path = rig.dir.path("f");
    std::fs::write(&path, b"one").unwrap();
    let file = rig.lookup(rig.root, "f");
    let h = rig.open(file, Rights::WRITE);

    let mode = |mode| std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(&path, mode(0o444)).unwrap();
    assert_eq!(append(&rig, h, b"two"), Err(Error::Denied));
    std::fs::set_permissions(&path, mode(0o644)).unwrap();

    // A save under way would put its own file over the append.
    let (api, input) = (staging::hash(), encode(&6_u64));
    let out = rig.ok(Op::Call { h, api, method: 0, input });
    let Out::Bytes(job) = out else { panic!("{out:?}") };
    let job = rig.open(decode(&job).unwrap(), Rights::READ);
    assert_eq!(append(&rig, h, b"two"), Err(Error::Busy));
    rig.ok(Op::Close { h: job });
    assert_eq!(std::fs::read(&path).unwrap(), b"one");

    std::fs::remove_file(&path).unwrap();
    assert!(append(&rig, h, b"two").is_err());
    assert!(!path.exists());
}
