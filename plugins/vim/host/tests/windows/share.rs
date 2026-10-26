//! A stamped branch change uses the existing atomic weight installation.

use super::{Error, Windows, empty, read_current, windows};

#[test]
fn branch_share_refuses_stale_leaf_and_invalid_fraction_without_mutation() {
    let it = Windows::new("window-branch-share");
    it.split();
    let current = it.api(read_current).unwrap();
    let root = it.tabs(|call| call.inspect(current.tab)).unwrap().root;
    let node = it.api(|call| call.node(root)).unwrap();
    let request = windows::Share {
        revision: current.revision,
        node: root,
        share: 3,
        total: 7,
    };
    for invalid in [
        windows::Share { share: 0, ..request },
        windows::Share { share: 7, ..request },
        windows::Share { total: 0, ..request },
        windows::Share { node: node.first, ..request },
    ] {
        assert_eq!(it.api(|call| call.share(invalid)), Err(Error::Invalid));
        assert_eq!(it.api(read_current).unwrap(), current);
        assert_eq!(it.api(|call| call.node(root)).unwrap(), node);
    }
    it.api(|call| call.share(request.clone())).unwrap();
    let changed = it.api(|call| call.node(root)).unwrap();
    assert_eq!((changed.share, changed.total), (3, 7));
    assert_eq!((changed.first, changed.second), (node.first, node.second));
    assert_eq!(it.api(|call| call.share(request)), Err(Error::Stale));
    assert_eq!(it.api(|call| call.node(root)).unwrap(), changed);
}

#[test]
fn a_live_split_in_another_tab_is_not_a_share_target() {
    let it = Windows::new("window-share-other-tab");
    it.split();
    let first = it.api(read_current).unwrap();
    let root = it.tabs(|call| call.inspect(first.tab)).unwrap().root;
    it.tabs(|call| call.create(empty())).unwrap();
    let current = it.api(read_current).unwrap();
    let before = it.api(|call| call.node(root)).unwrap();
    assert_eq!(
        it.api(|call| call.share(windows::Share {
            revision: current.revision,
            node: root,
            share: 3,
            total: 7,
        })),
        Err(Error::Invalid)
    );
    assert_eq!(it.api(read_current).unwrap(), current);
    assert_eq!(it.api(|call| call.node(root)).unwrap(), before);
}
