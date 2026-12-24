//! The history a draft predicts: what the Server's tree will be once
//! the pending edits land, by modules/text's own rule for a state.
//!
//! The Server may also drop states to find bytes, or keep one a save
//! is publishing or a Client was opened on. A draft cannot know
//! either: until it next reads the Server's tree it may list states
//! that are gone. Their ids and head are right either way, and only
//! the Server picks a state by id.

use super::{Error, String, history};

use reovim_text_api::SEVERAL;

/// As many nodes as modules/text keeps.
const STATES: usize = reovim_text_api::HISTORY_STATES as usize;

/// The revision the next state made on `tree` gets. modules/text
/// numbers on from the newest state it ever made: that is not one
/// past head after an undo, nor the count of nodes after a drop.
pub(super) fn next(tree: &history::Tree) -> u64 {
    tree.nodes.last().map_or(1, |node| node.id + 1)
}

/// One more state on the head of `tree`, and head moves there. A full
/// tree first loses its oldest node that is neither head nor
/// published, whose children then hang from its parent.
pub(super) fn grow(tree: &mut history::Tree) {
    let id = next(tree);
    if tree.nodes.len() >= STATES {
        drop_oldest(tree);
    }
    let label = String::from("replace");
    tree.nodes.push(history::Node { id, parent: tree.head, label });
    tree.head = id;
}

/// The state predicted as `guess` is `made`, which is higher where
/// another Client typed something and undid it. How much higher.
pub(super) fn number(
    tree: &mut history::Tree,
    guess: u64,
    made: u64,
) -> Result<u64, Error> {
    let by = made.checked_sub(guess).ok_or(Error::Stale)?;
    renumber(tree, guess, by);
    Ok(by)
}

/// `tree` with its head, which was predicted, as the state `made`.
pub(super) fn landed(
    mut tree: history::Tree,
    made: Option<u64>,
) -> Result<history::Tree, Error> {
    let guess = tree.head;
    number(&mut tree, guess, made.unwrap_or(guess))?;
    Ok(tree)
}

/// The states predicted as `from` and after are `by` higher.
pub(super) fn renumber(tree: &mut history::Tree, from: u64, by: u64) {
    let ids = tree.nodes.iter_mut().flat_map(|n| [&mut n.id, &mut n.parent]);
    for id in ids.chain([&mut tree.head]).filter(|id| **id >= from) {
        *id += by;
    }
}

fn drop_oldest(tree: &mut history::Tree) {
    let kept = [tree.head, tree.published];
    let free = |node: &history::Node| !kept.contains(&node.id);
    let Some(index) = tree.nodes.iter().position(free) else { return };
    let gone = tree.nodes.remove(index);
    let children = tree.nodes[index..].iter_mut();
    for child in children.filter(|node| node.parent == gone.id) {
        child.parent = gone.parent;
        child.label = String::from(SEVERAL);
    }
}
