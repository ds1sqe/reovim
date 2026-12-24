//! How much of the pastes that wait is kept.

use alloc::vec::Vec;

use super::{PASTE, Paste, Refused};

#[test]
fn pastes_that_wait_are_bounded_and_give_their_room_back() {
    let long = || Paste::new(alloc::vec![b'x'; PASTE]);
    let over = Paste::new(alloc::vec![b'x'; PASTE + 1]);
    assert_eq!(over.text(), Err(Refused::Long));
    // Other tests hold a little of the same room.
    let mut kept: Vec<_> = (0..3).map(|_| long()).collect();
    assert!(kept.iter().all(|paste| paste.text().is_ok()));
    kept.extend([long(), long()]);
    assert_eq!(kept[4].text(), Err(Refused::Long), "no room for a fifth");
    drop(kept);
    assert!(long().text().is_ok(), "the room is there again");
}
