//! Each rig has files of its own.

use reovim_rig::Rig;

/// Two tests may give one name, and run side by side.
#[test]
fn two_rigs_of_one_name_share_no_file() {
    let (first, second) = (Rig::new("same"), Rig::new("same"));
    first.file("note", b"first");
    second.file("note", b"second");
    assert_eq!(first.disk("note"), b"first");
    drop(second);
    assert_eq!(first.disk("note"), b"first");
}
