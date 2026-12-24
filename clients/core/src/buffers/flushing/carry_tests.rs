//! Corrections under later edits.

use super::*;

#[test]
fn a_later_edit_keeps_its_place_over_a_correction() {
    let patch = |at, text: &str| readback::Patch { at, text: text.into() };
    let edit = |at, text: &str| text::Edit {
        at,
        len: text.len() as u64,
        text: text.into(),
    };
    let mut patches = alloc::vec![patch(2, "abcdef"), patch(20, "z")];
    let later = [edit(0, "123"), edit(4, "4"), edit(7, "56"), edit(30, "7")];
    uncover(&mut patches, &later).unwrap();
    assert_eq!(patches, [patch(3, "b"), patch(5, "de"), patch(20, "z")]);
    uncover(&mut patches, &[edit(20, "y")]).unwrap();
    assert_eq!(patches.len(), 2);
    let wide = patch(0, "é");
    assert_eq!(
        uncover(&mut alloc::vec![wide], &[edit(0, "x")]),
        Err(Error::Stale)
    );
}
