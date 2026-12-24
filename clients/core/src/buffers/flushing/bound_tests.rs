//! A draft and its flushes across the history's declared bound: the
//! revision predicted is the one modules/text makes there, and the
//! tree a reader is given stays within the bound.

use super::super::history_turn::tests::candidate;
use super::*;
use reovim_text_api::SEVERAL;

const STATES: u64 = reovim_text_api::HISTORY_STATES as u64;

fn node(id: u64, parent: u64) -> history::Node {
    history::Node { id, parent, label: "replace".into() }
}

/// The same for a node whose parent went.
fn several(id: u64, parent: u64) -> history::Node {
    history::Node { label: SEVERAL.into(), ..node(id, parent) }
}

/// A full history: `first`, published, and each later state made on
/// the one before it, up to head.
fn full(first: u64) -> history::Tree {
    let parent = |id| if id == first { 0 } else { id - 1 };
    let nodes = (first..first + STATES).map(|id| node(id, parent(id)));
    history::Tree {
        nodes: nodes.collect(),
        head: first + STATES - 1,
        published: first,
    }
}

/// What modules/text leaves of `tree` after one edit on its head: the
/// second state, the oldest that is neither head nor published, made
/// way and its child hangs from the first.
fn edited(tree: &history::Tree) -> history::Tree {
    let mut next = tree.clone();
    next.nodes.remove(1);
    next.nodes[1] = several(next.nodes[1].id, next.nodes[0].id);
    next.head = tree.nodes.last().unwrap().id + 1;
    next.nodes.push(node(next.head, tree.head));
    next
}

fn typing(tree: history::Tree) -> Draft {
    let mut draft = candidate(tree.clone());
    draft.tree = Some(tree);
    draft.pending.push(text::Edit { at: 0, len: 0, text: "x".into() });
    draft
}

/// A flush over `tree` composed into three steps: bytes that are not
/// text go down raw, 65,536 a write.
fn composed(tree: history::Tree) -> Flush {
    let old = "a".repeat(3 * 65_536);
    let new = Rc::new(alloc::vec![0xff; 3 * 65_536]);
    let mut draft = candidate(tree.clone());
    draft.tree = Some(tree);
    draft.raw = true;
    draft.bytes = new.clone();
    draft.working = Some(Working::replacement(old, &new));
    let mut flush = Flush::new(&mut draft).unwrap();
    while flush.composer.is_some() {
        flush.compose_turn().unwrap();
    }
    assert_eq!(flush.steps.len(), 2, "three steps, the first loaded");
    flush
}

#[test]
fn a_draft_at_the_bound_predicts_the_tree_the_server_will_have() {
    let base = full(1);
    let draft = typing(base.clone());
    assert_eq!(draft.revision(), Ok(STATES + 1));
    let tree = draft.tree().unwrap();
    assert_eq!(tree.nodes.len() as u64, STATES, "the declared bound");
    assert_eq!(tree.nodes[..2], [node(1, 0), several(3, 1)], "2 made way");
    assert_eq!(tree, edited(&base));
}

/// After drops the newest id is past the count, and after an undo it
/// is past head: the next revision is one past the newest either way.
#[test]
fn a_draft_numbers_on_from_the_newest_state_not_from_the_count() {
    let mut base = full(6);
    base.head -= 2;
    let draft = typing(base.clone());
    assert_eq!(draft.revision(), Ok(STATES + 6));
    let tree = draft.tree().unwrap();
    assert_eq!(tree, edited(&base));
    assert_eq!(tree.nodes.last(), Some(&node(STATES + 6, STATES + 3)));
}

#[test]
fn a_draft_below_the_bound_keeps_every_state() {
    let mut base = full(1);
    base.nodes.pop();
    base.head -= 1;
    let tree = typing(base.clone()).tree().unwrap();
    assert_eq!(tree.nodes[..base.nodes.len()], base.nodes);
    assert_eq!(tree.nodes.last(), Some(&node(STATES, STATES - 1)));
}

#[test]
fn a_composed_flush_numbers_each_step_on_and_stays_within_the_bound() {
    let base = full(1);
    let mut flush = composed(base.clone());
    assert_eq!(flush.predicted, edited(&edited(&edited(&base))));
    assert_eq!(flush.step_head(), STATES + 1);
    assert!(flush.next_step());
    assert_eq!(flush.expected, STATES + 1);
    assert_eq!(flush.step_head(), STATES + 2);
}

/// A write whose reply was lost is looked up in the Server's tree:
/// unchanged, it never landed; one edit on, it did.
#[test]
fn a_lost_reply_at_the_bound_is_told_from_a_write_that_landed() {
    let base = full(1);
    let mut flush = Flush::new(&mut typing(base.clone())).unwrap();
    let unchanged = flush.reconcile_head(&encode(&base), false);
    assert_eq!(unchanged, Err(Error::Cancelled));
    assert!(flush.resolved);
    let landed = edited(&base);
    let mut flush = Flush::new(&mut typing(base.clone())).unwrap();
    assert_eq!(flush.reconcile_head(&encode(&landed), false), Ok(()));
    assert_eq!(flush.tree, Some(landed));
    let mut other = edited(&base);
    other.nodes.last_mut().unwrap().parent = 1;
    let mut flush = Flush::new(&mut typing(base)).unwrap();
    assert_eq!(flush.reconcile_head(&encode(&other), false), Err(Error::Stale));
}

/// The Server drops states for bytes too, which a draft cannot know:
/// the write is told by the newest state alone. One another Client
/// has since undone, or built on, is neither landed nor unsent.
#[test]
fn a_lost_reply_is_told_though_the_draft_lists_dropped_states() {
    let nodes = alloc::vec![node(1, 0), node(2, 1), node(3, 2), node(4, 3)];
    let base = history::Tree { nodes, head: 4, published: 1 };
    let mut unsent = base.clone();
    unsent.nodes = alloc::vec![node(1, 0), node(4, 1)];
    let told = |tree: &history::Tree| {
        let mut flush = Flush::new(&mut typing(base.clone())).unwrap();
        flush.reconcile_head(&encode(tree), false)
    };
    assert_eq!(told(&unsent), Err(Error::Cancelled));
    let moved = history::Tree { head: 1, ..unsent.clone() };
    assert_eq!(told(&moved), Err(Error::Stale), "another Client's undo");
    let mut landed = unsent;
    landed.nodes.push(node(5, 4));
    landed.head = 5;
    assert_eq!(told(&landed), Ok(()));
    let undone = history::Tree { head: 4, ..landed.clone() };
    assert_eq!(told(&undone), Err(Error::Stale));
    let mut built = landed;
    built.nodes.push(node(6, 5));
    assert_eq!(told(&built), Err(Error::Stale), "5 is head, not newest");
    built.head = 6;
    assert_eq!(told(&built), Err(Error::Stale));
}

/// Every child of the node a full tree loses hangs from its parent.
#[test]
fn a_draft_at_the_bound_moves_every_child_of_the_dropped_state() {
    let mut base = full(1);
    base.nodes[3].parent = 2;
    base.nodes[5].parent = 2;
    let tree = typing(base).tree().unwrap();
    let moved = [several(3, 1), several(4, 1), node(5, 4), several(6, 1)];
    assert_eq!(tree.nodes[1..5], moved);
}

/// Each step answers the revision it made; the steps after it and the
/// flushes behind it number on from there. None is lower.
#[test]
fn every_step_takes_the_revision_it_made() {
    let mut flush = composed(full(1));
    assert_eq!(flush.numbered(STATES), Err(Error::Stale));
    assert_eq!(flush.numbered(STATES + 1), Ok(()));
    assert_eq!(flush.predicted, composed(full(1)).predicted);
    assert_eq!(flush.numbered(STATES + 3), Ok(()));
    assert!(flush.next_step());
    assert_eq!((flush.expected, flush.step_head()), (STATES + 3, STATES + 4));
    assert_eq!(flush.numbered(STATES + 7), Ok(()));
    assert_eq!(flush.predicted.head, STATES + 8);
    let last = flush.predicted.nodes.iter().rev().take(4);
    let last: Vec<_> = last.map(|node| (node.id, node.parent)).collect();
    let steps = [
        (STATES + 8, STATES + 7),
        (STATES + 7, STATES + 3),
        (STATES + 3, STATES),
        (STATES, STATES - 1),
    ];
    assert_eq!(last, steps);
}

/// A lost reply does not say the number; the Server's tree does, also
/// where another Client typed something and undid it in between.
#[test]
fn a_lost_reply_is_told_with_the_revision_the_write_made() {
    let base = full(1);
    let mut landed = edited(&base);
    landed.nodes.last_mut().unwrap().id += 2;
    landed.head += 2;
    let mut flush = Flush::new(&mut typing(base)).unwrap();
    assert_eq!(flush.reconcile_head(&encode(&landed), false), Ok(()));
    assert_eq!(
        (flush.step_head(), flush.predicted.head),
        (STATES + 3, STATES + 3)
    );
}

#[test]
fn a_lost_reply_to_one_step_of_a_composed_flush_is_reconciled() {
    let base = full(1);
    let first = edited(&base);
    let mut flush = composed(base.clone());
    let unchanged = flush.reconcile_head(&encode(&base), false);
    assert_eq!(unchanged, Err(Error::Cancelled));
    assert_eq!(flush.reconcile_head(&encode(&first), false), Ok(()));
    assert!(flush.next_step());
    let unchanged = flush.reconcile_head(&encode(&first), false);
    assert_eq!(unchanged, Err(Error::Cancelled), "the second step did not");
    let second = edited(&first);
    assert_eq!(flush.reconcile_head(&encode(&second), false), Ok(()));
    let stale = flush.reconcile_head(&encode(&base), false);
    assert_eq!(stale, Err(Error::Stale), "neither before nor after it");
}
