use super::{Error, Flags, Node, Owner, ROOT, Rd};
use alloc::vec;

#[test]
fn child_order_refuses_missing_extra_and_duplicate_identities() {
    let mut parent = Node::new(Owner::Container, ROOT, None, Flags::READ, 0);
    let first = Rd(81);
    let second = Rd(82);
    parent.children = vec![first, second];
    for invalid in
        [vec![first], vec![first, second, Rd(83)], vec![first, first]]
    {
        assert_eq!(parent.order_children(&invalid), Err(Error::Invalid));
        assert_eq!(parent.children, vec![first, second]);
    }
    parent.order_children(&[second, first]).unwrap();
    assert_eq!(parent.children, vec![second, first]);
    parent.order_children(&[second, first]).unwrap();
    assert_eq!(parent.children, vec![second, first]);
}
