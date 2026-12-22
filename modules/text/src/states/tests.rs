use super::*;

/// Freed one inside another, this many would not fit the stack.
#[test]
fn a_long_chain_of_dropped_states_is_freed_in_a_loop() {
    for whole in [false, true] {
        let mut newest = Chain::new(Vec::new());
        for _ in 0..200_000 {
            let next = Chain::new(Vec::new());
            next.before.replace(Some(newest));
            newest = next;
        }
        if whole {
            drop(newest);
        } else {
            let each = History::byte_cost(&Vec::new());
            assert_eq!(freed(newest), 200_001 * each);
        }
    }
}

/// The list of states may hold twice what it uses, and a counted
/// chain has two counters before it.
#[test]
fn a_state_without_patches_is_charged_all_the_memory_it_takes() {
    let state = 2 * size_of::<State>();
    let chain = size_of::<Chain>() + 2 * size_of::<usize>();
    assert_eq!(History::byte_cost(&Vec::new()), state + chain);
}
