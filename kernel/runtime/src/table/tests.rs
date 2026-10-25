use alloc::collections::BTreeMap;
use alloc::vec;

use super::{CONTAINER, Node, Owner, ROOT, Table};
use reovim_kernel_interface::{Error, Rd};

fn insert(table: &mut Table, parent: Rd, name: Option<&str>) -> Rd {
    table.check_name(parent, name).unwrap();
    let rd = table.insert(
        parent,
        name,
        Owner::Kernel(Node::Container),
        CONTAINER,
        1,
    );
    assert_index(table);
    rd
}

fn assert_index(table: &Table) {
    for (rd, entry) in table.all() {
        let expected: BTreeMap<_, _> = entry
            .children
            .iter()
            .filter_map(|child| {
                let row = table.get(*child).unwrap();
                assert_eq!(row.parent, Some(rd));
                row.name.clone().map(|name| (name, *child))
            })
            .collect();
        assert_eq!(entry.named, expected);
    }
}

#[test]
fn names_follow_registration_rename_and_removal_in_listing_order() {
    let mut table = Table::new(1);
    assert_index(&table);
    let parent = insert(&mut table, ROOT, Some("parent"));
    let z = insert(&mut table, parent, Some("z"));
    let unnamed = insert(&mut table, parent, None);
    let a = insert(&mut table, parent, Some("a"));
    assert_eq!(table.child(parent, "z"), Some(z));
    assert_eq!(table.child(parent, "a"), Some(a));
    assert_eq!(table.child(parent, ""), None);
    assert_eq!(table.child(Rd(u64::MAX), "a"), None);

    table.rename(z, Some("b")).unwrap();
    assert_index(&table);
    assert_eq!(table.child(parent, "z"), None);
    assert_eq!(table.child(parent, "b"), Some(z));
    table.rename(unnamed, Some("z")).unwrap();
    assert_index(&table);
    assert_eq!(table.child(parent, "z"), Some(unnamed));
    table.rename(a, None).unwrap();
    assert_index(&table);
    assert_eq!(table.child(parent, "a"), None);
    table.rename(a, Some("a")).unwrap();
    assert_index(&table);
    assert_eq!(table.get(parent).unwrap().children, vec![z, unnamed, a]);

    table.remove(unnamed).unwrap();
    assert_index(&table);
    assert_eq!(table.child(parent, "z"), None);
    assert_eq!(table.get(parent).unwrap().children, vec![z, a]);
    let reused = insert(&mut table, parent, Some("z"));
    assert_eq!(table.child(parent, "z"), Some(reused));
    assert_eq!(table.get(parent).unwrap().children, vec![z, a, reused]);
}

#[test]
fn refused_names_leave_rows_and_index_unchanged() {
    let mut table = Table::new(1);
    let parent = insert(&mut table, ROOT, Some("parent"));
    let a = insert(&mut table, parent, Some("a"));
    let b = insert(&mut table, parent, Some("b"));
    for name in ["a", "", "bad/name", "bad\0name"] {
        assert_eq!(table.check_name(parent, Some(name)), Err(Error::Invalid));
        assert_eq!(table.rename(b, Some(name)), Err(Error::Invalid));
        assert_index(&table);
        assert_eq!(table.child(parent, "a"), Some(a));
        assert_eq!(table.child(parent, "b"), Some(b));
        assert_eq!(table.get(parent).unwrap().children, vec![a, b]);
        assert_eq!(table.get(b).unwrap().name.as_deref(), Some("b"));
    }
    assert_eq!(table.rename(a, Some("a")), Err(Error::Invalid));
    assert_index(&table);
}

#[test]
fn subtree_removal_leaves_other_parents_and_reused_names_intact() {
    let mut table = Table::new(1);
    let parent = insert(&mut table, ROOT, Some("parent"));
    let other = insert(&mut table, ROOT, Some("other"));
    let a = insert(&mut table, parent, Some("a"));
    let b = insert(&mut table, a, Some("b"));
    let same_name = insert(&mut table, other, Some("a"));
    for rd in table.subtree(parent) {
        table.remove(rd).unwrap();
        assert_index(&table);
    }
    assert!(!table.exists(parent));
    assert!(!table.exists(a));
    assert!(!table.exists(b));
    assert_eq!(table.child(ROOT, "parent"), None);
    assert_eq!(table.child(other, "a"), Some(same_name));
    let replacement = insert(&mut table, ROOT, Some("parent"));
    assert_eq!(table.child(ROOT, "parent"), Some(replacement));
}
