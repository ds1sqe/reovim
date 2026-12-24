//! Which Buffer is reached before what stands at its path.

use super::*;
use reovim_module_text::unsaved;

fn over(rig: &Rig, source: Rd) -> bool {
    let h = rig.open(rig.open, Rights::WRITE);
    let input = encode(&source);
    match rig.submit(Op::Call { h, api: unsaved::hash(), method: 0, input }) {
        Reply::Ready(Ok(Out::Bytes(bytes))) => decode(&bytes).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unsaved_text_counts_whether_a_client_holds_it_or_not() {
    let rig = Rig::new("over");
    let source = rig.file("f", b"abc");
    assert!(!over(&rig, source), "no Buffer");
    let buffer = rig.buffer(source);
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert!(!over(&rig, source), "open and saved");
    assert_eq!(rig.replace(h, 0, 0, "x"), DONE);
    assert!(over(&rig, source), "open and unsaved");

    rig.ok(Op::Close { h });
    assert!(over(&rig, source), "unsaved, held by no Client");
    let path = rig.dir.0.join("f");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(over(&rig, source));
    assert_eq!(rig.buffer(source), buffer);
    assert_eq!(rig.read(buffer), b"xabc");

    std::fs::remove_dir(path).unwrap();
    let h = rig.open(buffer, Rights::READ | Rights::WRITE);
    assert_eq!(rig.history(h, 2, Vec::new()), DONE);
    rig.ok(Op::Close { h });
    assert!(!over(&rig, source), "saved, held by no Client");
}
