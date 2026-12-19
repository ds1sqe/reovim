//! `Rig::hold_paths` stops a Client that waits for a reply naming a place.

use reovim_client::ROOT;
use reovim_rig::Rig;

#[test]
#[should_panic(expected = "waited on a held path reply")]
fn a_held_rig_fails_a_wait_for_info() {
    let rig = Rig::new("held-info");
    let mut client = rig.client();
    rig.hold_paths(true);
    let _ = client.info(ROOT);
}

#[test]
#[should_panic(expected = "waited on a held path reply")]
fn a_held_rig_fails_a_wait_for_a_parent() {
    let rig = Rig::new("held-parent");
    let mut client = rig.client();
    rig.hold_paths(true);
    let _ = client.parent(ROOT);
}

#[test]
fn a_released_rig_answers_again() {
    let rig = Rig::new("held-released");
    let mut client = rig.client();
    rig.hold_paths(true);
    rig.hold_paths(false);
    assert!(client.info(ROOT).is_ok());
}
