//! Log entries keep their sequence, timestamp, mark, level and bytes.
mod common;
use common::{line, text};
use reovim_rig::Rig;

#[test]
fn entries_from_a_sequence_preserve_their_fields() {
    let rig = Rig::new("log-values");
    let host = common::host(&rig);
    let ctx = &host.own();
    let all = text(ctx, "log");
    assert!(all.starts_with("1 "), "{all}");
    assert!(all.contains(" kernel 6 load module=fs\n"), "{all}");
    let last = all.lines().next_back().unwrap();
    let seq: u64 = last.split(' ').next().unwrap().parse().unwrap();
    assert_eq!(text(ctx, &format!("log {seq}")), format!("{last}\n"));
    assert_eq!(text(ctx, &format!("log {}", seq + 1)), "");
    assert_eq!(line(ctx, "log \"bad\"").tier, 2);
}
