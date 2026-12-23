use reovim_rig::Rig;

use super::*;

#[test]
fn a_child_that_cannot_be_read_is_named_among_the_others() {
    let rig = Rig::new("listed-unread");
    let host = rig.host();
    let gone = Rd(u64::MAX);
    let ctx = &host.own();
    let shown = listed(ctx, alloc::vec![gone, reovim_sdk::walk::ROOT]);
    let names: Vec<_> = shown.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let said = format!("rd:{} (cannot be read: Invalid)", gone.0);
    assert!(names.contains(&said.as_str()), "{names:?}");
}
